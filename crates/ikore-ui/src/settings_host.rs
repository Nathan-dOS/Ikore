//! Settings pages over the host's own commands (Feature 28, `S13`): the Companion, this
//! computer (sleep, disk, build cleanup and history), runtime and accounts, and permissions.
//! Every control writes through the host, which validates it; nothing here keeps its own copy.

use std::collections::HashMap;

use gpui::{AnyElement, AppContext as _, Context, Entity, SharedString, Task, div, prelude::*, px};
use ikore_core::chat_service::ChatExecutionTargetRequest;
use ikore_core::host::Limits;
use ikore_core::host::accounts::CliAccountRecord;
use ikore_core::host::cleanup::{BuildReport, HistoryOffer, Recipe};
use ikore_core::host::permissions::{
    PermissionGrantActor, PermissionOverrideKind, PermissionOverrideRow,
};
use ikore_core::mcp::pool::ExternalMcpServerConfig;
use ikore_core::terminals::CliBackend;

use crate::app_model::AppModel;
use crate::select_menu::Choice;
use crate::settings::SettingsPage;
use crate::settings_ui::{
    PageContent, line, line_about, note, row, row_with, section, select, stacked_row, switch,
};
use crate::text_input::NativeTextInput;
use crate::theme;
use crate::widgets::ButtonVariant;

/// CLIs that take extra accounts and process limits.
const METERED: [CliBackend; 3] = [CliBackend::Claude, CliBackend::Codex, CliBackend::Gemini];
const GB: u64 = 1_000_000_000;

/// The inputs of the pages, created the first time a page needs them.
pub(crate) struct HostForms {
    pub account_label: Entity<NativeTextInput>,
    pub cleanup_directory: Entity<NativeTextInput>,
    pub cleanup_executable: Entity<NativeTextInput>,
    pub cleanup_args: Entity<NativeTextInput>,
    pub server_id: Entity<NativeTextInput>,
    pub server_command: Entity<NativeTextInput>,
    pub server_args: Entity<NativeTextInput>,
    pub server_env: Entity<NativeTextInput>,
    pub permission_agent: Entity<NativeTextInput>,
    pub permission_value: Entity<NativeTextInput>,
}

/// What the pages show, read from the host.
#[derive(Default)]
pub(crate) struct HostSettings {
    pub limits: Option<Limits>,
    pub accounts: Vec<CliAccountRecord>,
    pub project_accounts: HashMap<CliBackend, String>,
    pub process_limits: HashMap<CliBackend, u32>,
    pub servers: Vec<ExternalMcpServerConfig>,
    pub overrides: Vec<PermissionOverrideRow>,
    pub recipe: Option<Recipe>,
    pub cleanup_threshold_gb: u64,
    pub report: Option<BuildReport>,
    pub history: Option<HistoryOffer>,
    /// The one action waiting for its second click.
    pub confirm: Option<&'static str>,
    pub new_account_backend: Option<CliBackend>,
    pub new_permission_kind: Option<PermissionOverrideKind>,
    pub busy: Option<&'static str>,
    pub error: Option<String>,
    pub message: Option<String>,
    pub project: Option<String>,
    pub forms: Option<HostForms>,
    pub task: Option<Task<()>>,
    pub act: Option<Task<()>>,
}

struct Read {
    limits: Limits,
    accounts: Vec<CliAccountRecord>,
    project_accounts: HashMap<CliBackend, String>,
    process_limits: HashMap<CliBackend, u32>,
    servers: Vec<ExternalMcpServerConfig>,
    overrides: Vec<PermissionOverrideRow>,
    recipe: Option<Recipe>,
    threshold_gb: u64,
    history: HistoryOffer,
}

impl AppModel {
    /// Whether `page` reads the host's settings.
    pub(crate) fn is_host_page(page: SettingsPage) -> bool {
        matches!(
            page,
            SettingsPage::Machine
                | SettingsPage::Runtime
                | SettingsPage::Permissions
                | SettingsPage::Companion
        )
    }

    pub(crate) fn ensure_host_forms(&mut self, cx: &mut Context<Self>) {
        if self.host_settings.forms.is_some() {
            return;
        }
        let input = |placeholder: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| NativeTextInput::new(placeholder, cx).compact())
        };
        self.host_settings.forms = Some(HostForms {
            account_label: input("Account name, such as Work", cx),
            cleanup_directory: input("Folder, such as target", cx),
            cleanup_executable: input("Program, such as C:\\tools\\cargo.exe", cx),
            cleanup_args: input("Arguments, such as clean --profile dev", cx),
            server_id: input("Id, such as docs-search", cx),
            server_command: input("Command", cx),
            server_args: input("Arguments", cx),
            server_env: input("Environment variable names, separated by spaces", cx),
            permission_agent: input("Agent id, such as code", cx),
            permission_value: input("Folder, command or server", cx),
        });
    }

    /// Reads what the pages show, off the drawing thread.
    pub(crate) fn refresh_host_settings(&mut self, cx: &mut Context<Self>) {
        self.refresh_companion(cx);
        self.ensure_host_forms(cx);
        let project = self
            .chat
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string);
        self.follow_host_project(project.clone(), cx);
        self.follow_quota_accounts(true, cx);
        let Some(core) = self.core.clone() else {
            return;
        };
        let terminals = core.terminals();
        let runtime = core.runtime_handle().clone();
        self.host_settings.task = Some(cx.spawn(async move |this, cx| {
            let read = runtime
                .spawn_blocking(move || -> Result<Read, String> {
                    let persistence = core.persistence();
                    let error =
                        |error: ikore_core::persistence_service::PersistenceServiceError| {
                            error.to_string()
                        };
                    let mut project_accounts = HashMap::new();
                    let mut process_limits = HashMap::new();
                    for backend in METERED {
                        if let Some(project) = &project {
                            let account = persistence
                                .resolve_project_cli_account(project, backend)
                                .map_err(error)?;
                            project_accounts.insert(backend, account.account_id);
                        }
                        if let Ok(limit) = terminals.repository().process_limit(backend) {
                            process_limits.insert(backend, limit);
                        }
                    }
                    let (overrides, recipe) = match &project {
                        Some(project) => (
                            persistence
                                .list_permission_overrides(project)
                                .map_err(error)?,
                            persistence.cleanup_recipe(project).map_err(error)?,
                        ),
                        None => (Vec::new(), None),
                    };
                    let threshold_gb = match &project {
                        Some(project) => persistence
                            .cleanup_threshold(project)
                            .map_err(error)?
                            .map_or(0, |bytes| bytes / GB),
                        None => 0,
                    };
                    Ok(Read {
                        limits: persistence.host().limits(),
                        accounts: persistence.list_cli_accounts(None).map_err(error)?,
                        project_accounts,
                        process_limits,
                        servers: persistence.list_external_mcp_servers().map_err(error)?,
                        overrides,
                        recipe,
                        threshold_gb,
                        history: persistence.history_offer().map_err(error)?,
                    })
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|read| read);
            let _ = this.update(cx, |model, cx| {
                match read {
                    Ok(read) => model.take_host_settings(read, cx),
                    Err(error) => model.host_settings.error = Some(error),
                }
                cx.notify();
            });
        }));
    }

    /// The pages speak of the open project: what was written or armed for another one goes, so
    /// that saving never writes one project's values on the next.
    fn follow_host_project(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        if self.host_settings.project == project {
            return;
        }
        self.host_settings.project = project;
        self.host_settings.recipe = None;
        self.host_settings.overrides.clear();
        self.host_settings.project_accounts.clear();
        self.host_settings.cleanup_threshold_gb = 0;
        self.host_settings.confirm = None;
        if let Some(forms) = &self.host_settings.forms {
            for input in [
                &forms.cleanup_directory,
                &forms.cleanup_executable,
                &forms.cleanup_args,
                &forms.permission_agent,
                &forms.permission_value,
            ] {
                input.update(cx, |input, cx| input.clear(cx));
            }
        }
    }

    fn take_host_settings(&mut self, read: Read, cx: &mut Context<Self>) {
        let state = &mut self.host_settings;
        state.limits = Some(read.limits);
        state.accounts = read.accounts;
        state.project_accounts = read.project_accounts;
        state.process_limits = read.process_limits;
        state.servers = read.servers;
        state.overrides = read.overrides;
        state.history = Some(read.history);
        state.cleanup_threshold_gb = read.threshold_gb;
        if state.recipe != read.recipe {
            if let (Some(forms), Some(recipe)) = (&state.forms, &read.recipe) {
                forms.cleanup_directory.update(cx, |input, cx| {
                    input.set_value(recipe.directory.clone(), cx)
                });
                forms.cleanup_executable.update(cx, |input, cx| {
                    input.set_value(recipe.executable.to_string_lossy().into_owned(), cx)
                });
                forms
                    .cleanup_args
                    .update(cx, |input, cx| input.set_value(recipe.args.join(" "), cx));
            }
            state.recipe = read.recipe;
        }
    }

    /// Runs one host command off the drawing thread, says what happened and reads again.
    fn host_act(
        &mut self,
        name: &'static str,
        cx: &mut Context<Self>,
        act: impl FnOnce(&ikore_core::AppCore) -> Result<Option<String>, String> + Send + 'static,
    ) {
        let Some(core) = self.core.clone() else {
            return;
        };
        if self.host_settings.busy.is_some() {
            return;
        }
        self.host_settings.busy = Some(name);
        self.host_settings.confirm = None;
        self.host_settings.error = None;
        self.host_settings.message = None;
        let runtime = core.runtime_handle().clone();
        self.host_settings.act = Some(cx.spawn(async move |this, cx| {
            let done = runtime
                .spawn_blocking(move || act(&core))
                .await
                .map_err(|error| error.to_string())
                .and_then(|done| done);
            let _ = this.update(cx, |model, cx| {
                model.host_settings.busy = None;
                match done {
                    Ok(message) => model.host_settings.message = message,
                    Err(error) => model.host_settings.error = Some(error),
                }
                model.refresh_host_settings(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn set_limits(&mut self, change: impl FnOnce(&mut Limits), cx: &mut Context<Self>) {
        let Some(mut limits) = self.host_settings.limits else {
            return;
        };
        change(&mut limits);
        self.host_settings.limits = Some(limits);
        self.host_act("limits", cx, move |core| {
            core.persistence()
                .update_host_limits(limits)
                .map_err(|error| error.to_string())?;
            Ok(None)
        });
    }

    /// The choices of the host pages' menus.
    pub(crate) fn host_choices(&self, id: &str, cx: &gpui::App) -> Option<Vec<Choice>> {
        let limits = self.host_settings.limits.unwrap_or_default();
        let numbers = |current: u64, options: &[u64], unit: &str| {
            let mut all = options.to_vec();
            if !all.contains(&current) {
                all.push(current);
                all.sort_unstable();
            }
            all.into_iter()
                .map(|value| {
                    Choice::new(
                        value.to_string(),
                        format!("{value}{unit}"),
                        value == current,
                    )
                })
                .collect::<Vec<_>>()
        };
        Some(match id {
            "host-yellow-percent" => {
                numbers(u64::from(limits.yellow_percent), &[10, 15, 20, 25], "%")
            }
            "host-yellow-bytes" => numbers(limits.yellow_bytes / GB, &[25, 50, 100, 200], " GB"),
            "host-red-percent" => numbers(u64::from(limits.red_percent), &[3, 5, 8, 10], "%"),
            "host-red-bytes" => numbers(limits.red_bytes / GB, &[5, 10, 15, 25, 50], " GB"),
            "host-cache" => numbers(limits.cache_bytes / GB, &[5, 10, 20, 50, 100], " GB"),
            "host-max-clis" => numbers(
                u64::from(limits.max_concurrent_clis),
                &[4, 8, 15, 30, 60],
                "",
            ),
            "host-cpu-cap" => numbers(
                u64::from(limits.background_cpu_cap_percent),
                &[25, 50, 75, 100],
                "%",
            ),
            // The limit is of what was spent; what is left stands beside it, so nobody inverts it.
            "host-quota-limit" => numbers(
                u64::from(limits.quota_limit_percent),
                &[70, 80, 90, 95, 100],
                "% used",
            )
            .into_iter()
            .map(|choice| {
                let spent: u64 = choice.value.parse().unwrap_or(100);
                let left = 100_u64.saturating_sub(spent);
                Choice::new(
                    choice.value,
                    format!("{} · {left}% left", choice.label),
                    choice.selected,
                )
            })
            .collect(),
            "host-cleanup-threshold" => numbers(
                self.host_settings.cleanup_threshold_gb.max(1),
                &[5, 20, 50, 100, 300],
                " GB",
            ),
            "host-account-backend" => {
                let current = self
                    .host_settings
                    .new_account_backend
                    .unwrap_or(CliBackend::Claude);
                METERED
                    .iter()
                    .map(|backend| {
                        Choice::new(backend.as_str(), backend.label(), *backend == current)
                    })
                    .collect()
            }
            "host-permission-kind" => {
                let current = self
                    .host_settings
                    .new_permission_kind
                    .unwrap_or(PermissionOverrideKind::WriteFolder);
                [
                    (PermissionOverrideKind::ReadFolder, "read", "Read a folder"),
                    (
                        PermissionOverrideKind::WriteFolder,
                        "write",
                        "Write a folder",
                    ),
                    (PermissionOverrideKind::RunCommand, "run", "Run a command"),
                    (
                        PermissionOverrideKind::ExternalMcp,
                        "mcp",
                        "Use an external server",
                    ),
                    (PermissionOverrideKind::AskDeveloper, "ask", "Ask you"),
                    (
                        PermissionOverrideKind::Internet,
                        "internet",
                        "Use the internet",
                    ),
                ]
                .into_iter()
                .map(|(kind, value, label)| Choice::new(value, label, kind == current))
                .collect()
            }
            "companion-model" => self.companion_model_choices(false, cx),
            "companion-reserve" => self.companion_model_choices(true, cx),
            id if id.starts_with("host-processes-") => {
                let backend = CliBackend::parse(id.trim_start_matches("host-processes-"))?;
                let current = self.host_settings.process_limits.get(&backend).copied()?;
                numbers(u64::from(current), &[1, 2, 4, 8, 16, 1_000], "")
            }
            id if id.starts_with("host-project-account-") => {
                let backend = CliBackend::parse(id.trim_start_matches("host-project-account-"))?;
                let current = self
                    .host_settings
                    .project_accounts
                    .get(&backend)
                    .cloned()
                    .unwrap_or_else(|| ikore_core::host::accounts::PRIMARY_ACCOUNT_ID.to_owned());
                let mut choices = vec![Choice::new(
                    ikore_core::host::accounts::PRIMARY_ACCOUNT_ID,
                    "Primary (your own login)",
                    current == ikore_core::host::accounts::PRIMARY_ACCOUNT_ID,
                )];
                choices.extend(
                    self.host_settings
                        .accounts
                        .iter()
                        .filter(|account| account.backend == backend && !account.is_primary)
                        .map(|account| {
                            Choice::new(&account.id, &account.label, current == account.id)
                        }),
                );
                choices
            }
            _ => return None,
        })
    }

    fn companion_model_choices(&self, reserve: bool, cx: &gpui::App) -> Vec<Choice> {
        let settings = &self.companion.settings;
        let current = if reserve {
            settings.fallback.as_ref()
        } else {
            settings.model.as_ref()
        };
        let value_of = |target: &ChatExecutionTargetRequest| match target {
            ChatExecutionTargetRequest::Cli { backend, model, .. } => format!(
                "cli:{}:{}",
                backend.as_str(),
                model.clone().unwrap_or_default()
            ),
            ChatExecutionTargetRequest::Api { connection_id } => format!("api:{connection_id}"),
        };
        let current = current.map(value_of);
        let chat = self.chat.read(cx);
        let mut choices = vec![Choice::new(
            "",
            if reserve {
                "No reserve"
            } else {
                "Follow the panel's last choice"
            },
            current.is_none(),
        )];
        for group in
            crate::companion_models::companion_models(chat, &self.agents.read(cx).model_catalogs)
        {
            for model in group.models {
                for offer in &model.routes {
                    let target = match &offer.route {
                        ikore_core::llm::ModelRoute::Cli(backend) => {
                            ChatExecutionTargetRequest::Cli {
                                backend: *backend,
                                model: Some(offer.model_id.clone()),
                                model_profile: None,
                            }
                        }
                        ikore_core::llm::ModelRoute::Api { connection_id }
                        | ikore_core::llm::ModelRoute::Gateway { connection_id } => {
                            ChatExecutionTargetRequest::Api {
                                connection_id: connection_id.clone(),
                            }
                        }
                    };
                    let value = value_of(&target);
                    let label = format!(
                        "{} \u{b7} {}",
                        offer.model_id,
                        crate::companion_models::route_text(chat, &offer.route)
                    );
                    let selected = current.as_deref() == Some(value.as_str());
                    choices.push(Choice::new(value, label, selected));
                }
            }
        }
        choices
    }

    pub(crate) fn apply_host_choice(&mut self, id: &str, value: &str, cx: &mut Context<Self>) {
        let number = value.parse::<u64>().ok();
        match (id, number) {
            ("host-yellow-percent", Some(n)) => self.set_limits(|l| l.yellow_percent = n as u8, cx),
            ("host-yellow-bytes", Some(n)) => self.set_limits(|l| l.yellow_bytes = n * GB, cx),
            ("host-red-percent", Some(n)) => self.set_limits(|l| l.red_percent = n as u8, cx),
            ("host-red-bytes", Some(n)) => self.set_limits(|l| l.red_bytes = n * GB, cx),
            ("host-cache", Some(n)) => self.set_limits(|l| l.cache_bytes = n * GB, cx),
            ("host-max-clis", Some(n)) => self.set_limits(|l| l.max_concurrent_clis = n as u32, cx),
            ("host-cpu-cap", Some(n)) => {
                self.set_limits(|l| l.background_cpu_cap_percent = n as u8, cx)
            }
            ("host-quota-limit", Some(n)) => {
                self.set_limits(|l| l.quota_limit_percent = n as u8, cx)
            }
            ("host-cleanup-threshold", Some(n)) => {
                self.host_settings.cleanup_threshold_gb = n;
                cx.notify();
            }
            ("host-account-backend", _) => {
                self.host_settings.new_account_backend = CliBackend::parse(value);
                cx.notify();
            }
            ("host-permission-kind", _) => {
                self.host_settings.new_permission_kind = match value {
                    "read" => Some(PermissionOverrideKind::ReadFolder),
                    "run" => Some(PermissionOverrideKind::RunCommand),
                    "mcp" => Some(PermissionOverrideKind::ExternalMcp),
                    "ask" => Some(PermissionOverrideKind::AskDeveloper),
                    "internet" => Some(PermissionOverrideKind::Internet),
                    _ => Some(PermissionOverrideKind::WriteFolder),
                };
                cx.notify();
            }
            ("companion-model" | "companion-reserve", _) => {
                let target = match value.split(':').collect::<Vec<_>>().as_slice() {
                    ["cli", backend, model] => {
                        CliBackend::parse(backend).map(|backend| ChatExecutionTargetRequest::Cli {
                            backend,
                            model: (!model.is_empty()).then(|| (*model).to_owned()),
                            model_profile: None,
                        })
                    }
                    ["api", connection] => Some(ChatExecutionTargetRequest::Api {
                        connection_id: (*connection).to_owned(),
                    }),
                    _ => None,
                };
                self.set_companion_model_choice(id == "companion-reserve", target, cx);
            }
            (id, Some(n)) if id.starts_with("host-processes-") => {
                let Some(backend) = CliBackend::parse(id.trim_start_matches("host-processes-"))
                else {
                    return;
                };
                let Some(limit) = std::num::NonZeroU32::new(n as u32) else {
                    return;
                };
                self.host_settings
                    .process_limits
                    .insert(backend, limit.get());
                self.host_act("processes", cx, move |core| {
                    core.terminals()
                        .repository()
                        .set_process_limit(backend, None, limit)
                        .map_err(|error| error.to_string())?;
                    Ok(None)
                });
            }
            (id, _) if id.starts_with("host-project-account-") => {
                let (Some(backend), Some(project)) = (
                    CliBackend::parse(id.trim_start_matches("host-project-account-")),
                    self.host_settings.project.clone(),
                ) else {
                    return;
                };
                let account = value.to_owned();
                self.host_act("account", cx, move |core| {
                    let extra = (account != ikore_core::host::accounts::PRIMARY_ACCOUNT_ID)
                        .then_some(account.as_str());
                    core.persistence()
                        .set_project_cli_account(&project, backend, extra)
                        .map_err(|error| error.to_string())?;
                    Ok(None)
                });
            }
            _ => {}
        }
    }

    fn add_cli_account(&mut self, cx: &mut Context<Self>) {
        let Some(forms) = &self.host_settings.forms else {
            return;
        };
        let label = forms.account_label.read(cx).value().trim().to_owned();
        let backend = self
            .host_settings
            .new_account_backend
            .unwrap_or(CliBackend::Claude);
        let input = forms.account_label.clone();
        if label.is_empty() {
            self.host_settings.error = Some("Name the account first.".into());
            cx.notify();
            return;
        }
        input.update(cx, |input, cx| input.clear(cx));
        self.host_act("account", cx, move |core| {
            let account = core
                .persistence()
                .register_extra_cli_account(backend, &label)
                .map_err(|error| error.to_string())?;
            Ok(Some(format!(
                "Added {}. Sign in with the command shown beside it.",
                account.label
            )))
        });
    }

    fn save_cleanup(&mut self, cx: &mut Context<Self>) {
        let (Some(forms), Some(project)) = (&self.host_settings.forms, &self.host_settings.project)
        else {
            return;
        };
        let recipe = Recipe {
            directory: forms.cleanup_directory.read(cx).value().trim().to_owned(),
            executable: forms.cleanup_executable.read(cx).value().trim().into(),
            args: crate::mcp_settings::split_args(forms.cleanup_args.read(cx).value().trim()),
        };
        let project = project.clone();
        let threshold = self.host_settings.cleanup_threshold_gb.max(1) * GB;
        self.host_act("cleanup", cx, move |core| {
            core.persistence()
                .declare_cleanup(&project, recipe, threshold)
                .map_err(|error| error.to_string())?;
            Ok(Some("The cleanup command was saved.".into()))
        });
    }

    fn measure_cleanup(&mut self, cx: &mut Context<Self>) {
        let (Some(core), Some(project)) = (self.core.clone(), self.host_settings.project.clone())
        else {
            return;
        };
        self.host_settings.busy = Some("measure");
        self.host_settings.error = None;
        let runtime = core.runtime_handle().clone();
        self.host_settings.act = Some(cx.spawn(async move |this, cx| {
            let report = runtime
                .spawn_blocking(move || {
                    core.persistence()
                        .measure_build(&project, ikore_core::host::cleanup::Measure::Panel)
                        .map_err(|error| error.to_string())
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|report| report);
            let _ = this.update(cx, |model, cx| {
                model.host_settings.busy = None;
                match report {
                    Ok(report) => model.host_settings.report = Some(report),
                    Err(error) => model.host_settings.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn run_cleanup_now(&mut self, cx: &mut Context<Self>) {
        if self.host_settings.confirm != Some("cleanup") {
            self.host_settings.confirm = Some("cleanup");
            cx.notify();
            return;
        }
        let (Some(project), Some(recipe)) = (
            self.host_settings.project.clone(),
            self.host_settings.recipe.clone(),
        ) else {
            return;
        };
        self.host_act("cleanup", cx, move |core| {
            let ran = core
                .runtime_handle()
                .block_on(core.persistence().run_approved_cleanup(&project, &recipe))
                .map_err(|error| error.to_string())?;
            Ok(Some(if ran {
                "The cleanup ran.".into()
            } else {
                "The cleanup did not run.".into()
            }))
        });
    }

    fn delete_old_history(&mut self, cx: &mut Context<Self>) {
        if self.host_settings.confirm != Some("history") {
            self.host_settings.confirm = Some("history");
            cx.notify();
            return;
        }
        self.host_act("history", cx, |core| {
            let removed = core
                .persistence()
                .delete_old_history()
                .map_err(|error| error.to_string())?;
            Ok(Some(format!(
                "Deleted {}.",
                crate::companion_reading::plural(removed as usize, "execution", "executions")
            )))
        });
    }

    fn save_external_server(&mut self, cx: &mut Context<Self>) {
        let Some(forms) = &self.host_settings.forms else {
            return;
        };
        let value = |input: &Entity<NativeTextInput>| input.read(cx).value().trim().to_owned();
        let id = value(&forms.server_id);
        let config = ExternalMcpServerConfig {
            name: id.clone(),
            id,
            command: value(&forms.server_command),
            args: crate::mcp_settings::split_args(&value(&forms.server_args)),
            env_var_refs: value(&forms.server_env)
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            active_by_default: false,
        };
        let inputs = [
            forms.server_id.clone(),
            forms.server_command.clone(),
            forms.server_args.clone(),
            forms.server_env.clone(),
        ];
        if config.id.is_empty() || config.command.is_empty() {
            self.host_settings.error = Some("A server needs an id and a command.".into());
            cx.notify();
            return;
        }
        for input in inputs {
            input.update(cx, |input, cx| input.clear(cx));
        }
        self.host_act("server", cx, move |core| {
            core.persistence()
                .save_external_mcp_server(&config)
                .map_err(|error| error.to_string())?;
            Ok(Some(format!("Added {}.", config.name)))
        });
    }

    fn toggle_server_default(
        &mut self,
        mut server: ExternalMcpServerConfig,
        cx: &mut Context<Self>,
    ) {
        server.active_by_default = !server.active_by_default;
        self.host_act("server", cx, move |core| {
            core.persistence()
                .save_external_mcp_server(&server)
                .map_err(|error| error.to_string())?;
            Ok(None)
        });
    }

    fn delete_server(&mut self, id: String, cx: &mut Context<Self>) {
        self.host_act("server", cx, move |core| {
            core.persistence()
                .delete_external_mcp_server(&id)
                .map_err(|error| error.to_string())?;
            Ok(None)
        });
    }

    fn add_permission(&mut self, cx: &mut Context<Self>) {
        let (Some(forms), Some(project)) = (&self.host_settings.forms, &self.host_settings.project)
        else {
            return;
        };
        let agent = forms.permission_agent.read(cx).value().trim().to_owned();
        let value = forms.permission_value.read(cx).value().trim().to_owned();
        let input = forms.permission_value.clone();
        let kind = self
            .host_settings
            .new_permission_kind
            .unwrap_or(PermissionOverrideKind::WriteFolder);
        let project = project.clone();
        if agent.is_empty() || value.is_empty() {
            self.host_settings.error = Some("Name the agent and what it may do.".into());
            cx.notify();
            return;
        }
        input.update(cx, |input, cx| input.clear(cx));
        self.host_act("permission", cx, move |core| {
            core.persistence()
                .apply_permission_override(
                    &PermissionGrantActor::Developer,
                    &project,
                    &agent,
                    kind,
                    &value,
                )
                .map_err(|error| error.to_string())?;
            Ok(None)
        });
    }

    fn remove_permission(&mut self, row: PermissionOverrideRow, cx: &mut Context<Self>) {
        let Some(project) = self.host_settings.project.clone() else {
            return;
        };
        self.host_act("permission", cx, move |core| {
            core.persistence()
                .remove_permission_override(&project, &row.agent_id, row.kind, &row.value)
                .map_err(|error| error.to_string())?;
            Ok(None)
        });
    }
}

/// The message or error of the last action, above the sections.
fn outcome(model: &AppModel) -> Option<AnyElement> {
    let state = &model.host_settings;
    let (text, color) = match (&state.error, &state.message) {
        (Some(error), _) => (error.clone(), theme::danger()),
        (None, Some(message)) => (message.clone(), theme::success()),
        _ => return None,
    };
    Some(
        div()
            .debug_selector(|| "settings-host-outcome".into())
            .text_sm()
            .text_color(theme::words(color))
            .child(text)
            .into_any_element(),
    )
}

fn page(model: &AppModel, page: SettingsPage) -> PageContent {
    let mut content = PageContent::new(page.label()).description(page.description());
    if let Some(outcome) = outcome(model) {
        content = content.section("Last action", outcome);
    }
    content
}

fn waiting(content: PageContent) -> PageContent {
    content.section(
        "Status",
        section(
            "Status",
            None,
            vec![note("Reading the host's settings\u{2026}")],
        ),
    )
}

fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
    enabled: bool,
    cx: &mut Context<AppModel>,
    click: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    crate::widgets::settings_btn(id, label, variant, enabled, cx, click)
}

/// Two limits of which the first one reached counts.
fn either(first: AnyElement, second: AnyElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(first)
        .child(div().text_xs().text_color(theme::text_subtle()).child("or"))
        .child(second)
}

fn pair(first: AnyElement, second: AnyElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(first)
        .child(second)
}

pub(crate) fn companion_page(
    model: &AppModel,
    hl: Option<&str>,
    cx: &mut Context<AppModel>,
) -> PageContent {
    let projects = model.companion.projects.clone();
    let model_select = select("companion-model", model_value(model, false, cx), true, cx);
    let reserve_select = select("companion-reserve", model_value(model, true, cx), true, cx);
    let mut rows = Vec::new();
    for project in projects {
        let id = project.id.clone();
        let read = !project.excluded;
        rows.push(line(
            project.name.clone(),
            crate::settings_ui::switch_dynamic(
                format!("settings-companion-project:{}", project.name),
                read,
                cx,
                move |model, cx| model.set_companion_excluded(id.clone(), read, cx),
            ),
        ));
    }
    if rows.is_empty() {
        rows.push(note("Open a project to choose what the Companion reads."));
    }
    page(model, SettingsPage::Companion)
        .section(
            "Who answers",
            section(
                "Who answers",
                Some("The Companion has its own model and reserve, apart from each project's agents (N136). The reserve answers while the model's quota is over."),
                vec![
                    row("companion-model", hl, model_select),
                    row("companion-reserve", hl, reserve_select),
                ],
            ),
        )
        .section(
            "Projects it reads",
            section(
                "Projects it reads",
                Some("It reads every project unless you take it out. It never writes anything."),
                rows,
            ),
        )
}

fn model_value(model: &AppModel, reserve: bool, cx: &gpui::App) -> String {
    model
        .host_choices(
            if reserve {
                "companion-reserve"
            } else {
                "companion-model"
            },
            cx,
        )
        .into_iter()
        .flatten()
        .find(|choice| choice.selected)
        .map(|choice| choice.label.to_string())
        .unwrap_or_else(|| "Follow the panel's last choice".into())
}

fn current(model: &AppModel, id: &str, cx: &gpui::App) -> String {
    model
        .host_choices(id, cx)
        .into_iter()
        .flatten()
        .find(|choice| choice.selected)
        .map(|choice| choice.label.to_string())
        .unwrap_or_else(|| "not known".into())
}

fn choice(model: &AppModel, id: &'static str, cx: &mut Context<AppModel>) -> AnyElement {
    select(
        id,
        current(model, id, cx),
        model.host_settings.busy.is_none(),
        cx,
    )
}

pub(crate) fn machine_page(
    model: &AppModel,
    hl: Option<&str>,
    cx: &mut Context<AppModel>,
) -> PageContent {
    let content = page(model, SettingsPage::Machine);
    let Some(limits) = model.host_settings.limits else {
        return waiting(content);
    };
    let busy = model.host_settings.busy.is_some();
    let sleep = switch(
        "settings-prevent-sleep",
        limits.prevent_idle_sleep,
        !busy,
        cx,
        |model, cx| model.set_limits(|l| l.prevent_idle_sleep = !l.prevent_idle_sleep, cx),
    );
    let yellow = either(
        choice(model, "host-yellow-percent", cx),
        choice(model, "host-yellow-bytes", cx),
    );
    let red = either(
        choice(model, "host-red-percent", cx),
        choice(model, "host-red-bytes", cx),
    );
    let cache = choice(model, "host-cache", cx);

    let history = model.host_settings.history.as_ref();
    let history_text = history.map_or_else(
        || "Reading the history\u{2026}".to_owned(),
        |offer| {
            format!(
                "The history takes {} MB. {} finished more than {} days ago.",
                offer.bytes / 1_000_000,
                crate::companion_reading::plural(
                    offer.eligible as usize,
                    "execution",
                    "executions"
                ),
                offer.older_than_days
            )
        },
    );
    let eligible = history.map_or(0, |offer| offer.eligible);
    let confirming = model.host_settings.confirm == Some("history");
    let delete = button(
        "settings-delete-history",
        if confirming {
            "Delete them"
        } else {
            "Delete older than 90 days\u{2026}"
        },
        if confirming {
            ButtonVariant::Danger
        } else {
            ButtonVariant::Secondary
        },
        !busy && eligible > 0,
        cx,
        |model, cx| model.delete_old_history(cx),
    );
    let mut history_rows = vec![line(history_text, delete)];
    if confirming {
        history_rows.push(note("They leave the history for good. Click again to delete, or anywhere else to keep them."));
    }

    let mut cleanup_rows = Vec::new();
    if let (Some(forms), true) = (
        &model.host_settings.forms,
        model.host_settings.project.is_some(),
    ) {
        // A filled field shows no placeholder, so each one keeps its name beside it.
        let named = |name: &'static str, field: gpui::Entity<NativeTextInput>| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(gpui::px(84.0))
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(name),
                )
                .child(div().flex_1().min_w_0().child(field))
        };
        let inputs = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(named("Folder", forms.cleanup_directory.clone()))
            .child(named("Program", forms.cleanup_executable.clone()))
            .child(named("Arguments", forms.cleanup_args.clone()));
        cleanup_rows.push(stacked_row("build-cleanup", hl, inputs));
        cleanup_rows.push(row(
            "build-threshold",
            hl,
            choice(model, "host-cleanup-threshold", cx),
        ));
        let report = model.host_settings.report.as_ref().map(|report| {
            let gb = report.bytes / GB;
            let growth = report
                .weekly_growth
                .filter(|growth| *growth > 0)
                .map(|growth| format!(" and grew {} GB this week", growth as u64 / GB))
                .unwrap_or_default();
            format!(
                "{} takes {gb} GB{growth}.{}",
                report.directory,
                if report.offer {
                    " Run the project's cleanup?"
                } else {
                    ""
                }
            )
        });
        let save = button(
            "settings-save-cleanup",
            "Save command",
            ButtonVariant::Secondary,
            !busy,
            cx,
            |model, cx| model.save_cleanup(cx),
        );
        let measure = button(
            "settings-measure-build",
            "Measure now",
            ButtonVariant::Secondary,
            !busy && model.host_settings.recipe.is_some(),
            cx,
            |model, cx| model.measure_cleanup(cx),
        );
        let run_confirm = model.host_settings.confirm == Some("cleanup");
        let run = button(
            "settings-run-cleanup",
            if run_confirm {
                "Run it"
            } else {
                "Run cleanup\u{2026}"
            },
            if run_confirm {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Secondary
            },
            !busy && model.host_settings.recipe.is_some(),
            cx,
            |model, cx| model.run_cleanup_now(cx),
        );
        cleanup_rows.push(
            div()
                .py(gpui::px(9.0))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(save)
                .child(measure)
                .child(run)
                .into_any_element(),
        );
        if let Some(report) = report {
            cleanup_rows.push(note(report));
        }
    } else {
        cleanup_rows.push(note("Open a project to declare its cleanup command."));
    }

    content
        .section(
            "Sleep",
            section("Sleep", None, vec![row("host-sleep", hl, sleep)]),
        )
        .section(
            "Disk space",
            section(
                "Disk space",
                Some("Amber warns. Red keeps new executions that write or compile from starting."),
                vec![
                    row("disk-warning", hl, yellow),
                    row("disk-block", hl, red),
                    row("cache-budget", hl, cache),
                ],
            ),
        )
        .section(
            "Build folders",
            section(
                "Build folders",
                Some("The project's own cleanup command runs only with your approval, when no execution holds the folder."),
                cleanup_rows,
            ),
        )
        .section(
            "History",
            section(
                "History",
                Some("The app never deletes history by itself. What the Forge, publication or learning still uses stays."),
                history_rows,
            ),
        )
}

pub(crate) fn runtime_page(
    model: &AppModel,
    hl: Option<&str>,
    cx: &mut Context<AppModel>,
) -> PageContent {
    let content = page(model, SettingsPage::Runtime);
    let Some(limits) = model.host_settings.limits else {
        return waiting(content);
    };
    let busy = model.host_settings.busy.is_some();
    let max = choice(model, "host-max-clis", cx);
    let cpu = choice(model, "host-cpu-cap", cx);
    let eco = switch(
        "settings-eco-qos",
        limits.background_eco_qos,
        !busy,
        cx,
        |model, cx| model.set_limits(|l| l.background_eco_qos = !l.background_eco_qos, cx),
    );
    let quota = choice(model, "host-quota-limit", cx);
    let mut processes = vec![row("cli-concurrency", hl, max)];
    for backend in METERED {
        let id = format!("host-processes-{}", backend.as_str());
        let value = current(model, &id, cx);
        processes.push(row_with(
            &id.clone(),
            format!("{} processes at once", backend.label()).into(),
            None,
            None,
            false,
            select(id, value, !busy, cx),
        ));
    }
    processes.push(row("background-cpu", hl, cpu));
    processes.push(row("background-eco", hl, eco));

    let mut accounts = Vec::new();
    for account in &model.host_settings.accounts {
        if account.is_primary {
            continue;
        }
        let command = model.core.as_ref().and_then(|core| {
            core.persistence()
                .login_command_for_extra_account(account.backend, &account.id)
                .ok()
        });
        let copy = command.clone().map(|command| {
            button(
                format!("settings-copy-login:{}", account.id),
                "Copy sign-in command",
                ButtonVariant::Secondary,
                true,
                cx,
                move |_, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(command.clone()))
                },
            )
        });
        accounts.push(line(
            format!("{} \u{b7} {}", account.backend.label(), account.label),
            copy.unwrap_or_else(|| div().into_any_element()),
        ));
    }
    if accounts.is_empty() {
        accounts.push(note("Only your own login is used."));
    }
    if let Some(forms) = &model.host_settings.forms {
        let backend = choice(model, "host-account-backend", cx);
        let add = button(
            "settings-add-account",
            "Add account",
            ButtonVariant::Secondary,
            !busy,
            cx,
            |model, cx| model.add_cli_account(cx),
        );
        accounts.push(stacked_row(
            "cli-accounts",
            hl,
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(backend)
                .child(div().flex_1().child(forms.account_label.clone()))
                .child(add),
        ));
    }
    if model.host_settings.project.is_some() {
        for backend in METERED {
            let id = format!("host-project-account-{}", backend.as_str());
            let value = current(model, &id, cx);
            accounts.push(row_with(
                &id.clone(),
                format!("This project's {} account", backend.label()).into(),
                None,
                None,
                false,
                select(id, value, !busy, cx),
            ));
        }
    }
    accounts.push(note(
        "A second account may break a provider's terms of use. Check them before you sign in.",
    ));

    content
        .section("Processes", section("Processes", None, processes))
        .section(
            "Quota",
            section(
                "Quota",
                Some("Above this share of an account's quota a background execution waits; one you start warns first."),
                vec![row("quota-limit", hl, quota)],
            ),
        )
        .section(
            "Accounts",
            section(
                "Accounts",
                Some("Extra accounts keep their own folder. Ikore never signs in for you."),
                accounts,
            ),
        )
        .section(
            "Local models",
            section(
                "Local models",
                None,
                vec![note("Ollama runs outside Ikore: restarting it from the app is not supported. Start or restart it yourself.")],
            ),
        )
}

pub(crate) fn permissions_page(
    model: &AppModel,
    hl: Option<&str>,
    cx: &mut Context<AppModel>,
) -> PageContent {
    let content = page(model, SettingsPage::Permissions);
    let busy = model.host_settings.busy.is_some();
    let mut servers = Vec::new();
    for server in &model.host_settings.servers {
        let toggle_server = server.clone();
        let id = server.id.clone();
        let toggle = crate::settings_ui::switch_dynamic(
            format!("settings-server-default:{}", server.id),
            server.active_by_default,
            cx,
            move |model, cx| model.toggle_server_default(toggle_server.clone(), cx),
        );
        let delete = button(
            format!("settings-server-remove:{}", server.id),
            "Remove",
            ButtonVariant::Secondary,
            !busy,
            cx,
            move |model, cx| model.delete_server(id.clone(), cx),
        );
        let by_default =
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child(if server.active_by_default {
                    "on by default"
                } else {
                    "off by default"
                });
        servers.push(line_about(
            server.name.clone(),
            Some(format!("{} {}", server.command, server.args.join(" "))),
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(by_default)
                .child(pair(toggle, delete)),
        ));
    }
    if servers.is_empty() {
        servers.push(note("No external server is registered."));
    }
    if let Some(forms) = &model.host_settings.forms {
        let add = button(
            "settings-add-server",
            "Add server",
            ButtonVariant::Secondary,
            !busy,
            cx,
            |model, cx| model.save_external_server(cx),
        );
        servers.push(stacked_row(
            "external-mcp",
            hl,
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(forms.server_id.clone())
                .child(forms.server_command.clone())
                .child(forms.server_args.clone())
                .child(forms.server_env.clone())
                .child(div().flex().child(add)),
        ));
    }

    let mut permissions = Vec::new();
    for row in &model.host_settings.overrides {
        let what = match row.kind {
            PermissionOverrideKind::ReadFolder => "may read",
            PermissionOverrideKind::WriteFolder => "may write",
            PermissionOverrideKind::RunCommand => "may run",
            PermissionOverrideKind::ExternalMcp => "may use",
            PermissionOverrideKind::AskDeveloper => "may ask you about",
            PermissionOverrideKind::Internet => "may reach",
        };
        let removed = row.clone();
        permissions.push(line(
            format!("{} {what} {}", row.agent_label, row.value),
            button(
                format!("settings-permission-remove:{}:{}", row.agent_id, row.value),
                "Take back",
                ButtonVariant::Secondary,
                !busy,
                cx,
                move |model, cx| model.remove_permission(removed.clone(), cx),
            ),
        ));
    }
    if permissions.is_empty() {
        permissions.push(note("No local permission is granted in this project."));
    }
    if let (Some(forms), true) = (
        &model.host_settings.forms,
        model.host_settings.project.is_some(),
    ) {
        let kind = choice(model, "host-permission-kind", cx);
        let add = button(
            "settings-add-permission",
            "Grant",
            ButtonVariant::Secondary,
            !busy,
            cx,
            |model, cx| model.add_permission(cx),
        );
        permissions.push(stacked_row(
            "agent-permissions",
            hl,
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(180.0)).child(forms.permission_agent.clone()))
                .child(kind)
                .child(div().flex_1().child(forms.permission_value.clone()))
                .child(add),
        ));
    }

    content
        .section(
            "External servers",
            section(
                "External servers",
                Some("MCP servers your agents may use. An agent uses one only when its permissions name it; on by default suggests it to new agents."),
                servers,
            ),
        )
        .section(
            "Agent permissions",
            section(
                "Agent permissions",
                Some("Local permissions of this project, on top of each pipeline's own. They apply to the next execution."),
                permissions,
            ),
        )
}

#[cfg(test)]
#[path = "settings_host_tests.rs"]
mod tests;
