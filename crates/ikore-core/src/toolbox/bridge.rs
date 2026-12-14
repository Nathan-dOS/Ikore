//! Host tools share the authenticated Sky pipe, never its search budget.
//! The remote side chooses a declared index. It cannot supply argv or cwd.
use super::{
    approval::{Declaration, Kind},
    queues::Families,
};
use crate::{
    persistence_service::PersistenceService, secret_redactor::redact_secrets,
    sky_host::git_runner::CoreGitRunner,
};
use ikore_contracts::pipeline_file::AgentPermissionsV1;
use ikore_sky::{git_branch::GitRunner, tools::ExecutionId};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

pub struct Grant {
    service: PersistenceService,
    project: String,
    commands: Vec<Declaration>,
    git: bool,
    definition: Option<PathBuf>,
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
            commands: permissions
                .run_commands
                .iter()
                .cloned()
                .map(|command| Declaration {
                    command,
                    kind: Kind::Command,
                })
                .collect(),
            // An extension or subfolder grant cannot read a repository-wide diff.
            git: permissions
                .read_files
                .folders
                .iter()
                .any(|p| p == "." || p == "**")
                && permissions.read_files.extensions.is_empty(),
            definition,
            stop: CancellationToken::new(),
        }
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
        let mut list = vec![];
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
            "run_command" if obj.len() == 1 => {
                let i = args["index"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid_arguments")?;
                self.commands
                    .get(i)
                    .cloned()
                    .map(Call::Command)
                    .ok_or("tool_not_granted")
            }
            "git_status" | "git_diff" if obj.is_empty() && self.git => {
                Ok(Call::Git(tool == "git_diff"))
            }
            _ => Err("tool_not_granted"),
        }
    }
}
enum Call {
    Command(Declaration),
    Git(bool),
}
#[derive(Default)]
pub struct Bridge {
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
        matches!(name, "run_command" | "git_status" | "git_diff")
    }
    pub(crate) async fn dispatch(
        &self,
        id: &ExecutionId,
        tool: &str,
        args: &Value,
        live: impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let started = Instant::now();
        let grant = self.grant(id).ok_or("tool_not_granted")?;
        let call = grant.parse(tool, args)?;
        let queue = match call {
            Call::Command(_) => &self.queues.commands,
            Call::Git(_) => &self.queues.queries,
        };
        let _permit = queue.enter().await.map_err(|_| "toolbox_busy")?;
        if !live() || grant.stop.is_cancelled() {
            return Err("invalid_execution");
        }
        let wait = started.elapsed().as_micros();
        let result = match call {
            Call::Command(command) => {
                let out = grant
                    .service
                    .run_declared(
                        &grant.project,
                        &command,
                        grant.definition.as_deref(),
                        &grant.stop,
                    )
                    .await
                    .map_err(|e| match e {
                        crate::persistence_service::PersistenceServiceError::Cli {
                            code, ..
                        } if code == "cli_certificate" => "cli_certificate",
                        crate::persistence_service::PersistenceServiceError::Cli {
                            code, ..
                        } if code == "cli_process_growth" => "cli_process_growth",
                        crate::persistence_service::PersistenceServiceError::Cancelled(_) => {
                            "command_refused"
                        }
                        _ => "command_failed",
                    })?;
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
fn clean(text: &str) -> Result<String, &'static str> {
    let safe = redact_secrets(text).map_err(|_| "redaction_failed")?;
    Ok(safe.text.chars().take(128 * 1024).collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence_service::CreateProjectRequest;
    use ikore_contracts::pipeline_file::AllowedCommandV1;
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
