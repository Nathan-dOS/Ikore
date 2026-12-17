//! Local machine trust for an exact command, keyed independently for every
//! repository and use. Prompts are in memory. A restart cannot grant consent.
use super::{
    breaker,
    command::{Mode, Output, Resolved},
    environment::configured_network,
};
use crate::{
    persistence_service::{PersistenceService, PersistenceServiceError as Error},
    sky_host::git_runner::CoreGitRunner,
};
use ikore_contracts::pipeline_file::AllowedCommandV1;
use ikore_sky::git_branch::GitRunner;

use ikore_terminal::TerminalError;
use std::{collections::VecDeque, path::Path, sync::Mutex};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Test,
    Build,
    Format,
    Command,
    Cleanup,
    Shell,
}
#[derive(Debug, Clone)]
pub struct Declaration {
    pub kind: Kind,
    pub command: AllowedCommandV1,
}
fn quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:".contains(&b))
    {
        return s.into();
    }
    serde_json::to_string(s).expect("JSON string")
}
impl Declaration {
    pub fn text(&self) -> String {
        std::iter::once(&self.command.executable)
            .chain(self.command.args.iter())
            .map(|s| quote(s))
            .collect::<Vec<_>>()
            .join(" ")
    }
    fn key(&self, project: &str) -> String {
        format!(
            "host.trust.v1.{}.{:?}.{}",
            fingerprint(project),
            self.kind,
            fingerprint(&self.text())
        )
    }
    pub fn mode(&self) -> Mode {
        if self.kind == Kind::Shell {
            Mode::DeclaredShell
        } else {
            Mode::Direct
        }
    }
    fn resolve(&self, root: &Path) -> Result<Resolved, Error> {
        Resolved::new(root, &self.command, self.mode()).map_err(cli_error)
    }
}
pub fn fingerprint(text: &str) -> String {
    crate::mcp::sha256(text.trim())
}
fn cli_error(e: TerminalError) -> Error {
    Error::Cli {
        code: e.code().into(),
        message: e.to_string(),
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Once,
    Approve,
    Refuse,
}
#[derive(Debug, Clone)]
pub struct Question {
    pub id: u64,
    pub project: String,
    pub text: String,
    pub commit: Option<String>,
    pub requested_only: bool,
    pub interruption: Option<String>,
}
struct Pending {
    question: Question,
    reply: oneshot::Sender<Decision>,
}
#[derive(Default)]
struct State {
    last: u64,
    pending: VecDeque<Pending>,
    shutdown: bool,
}
#[derive(Default)]
pub struct Checkpoints(Mutex<State>);
impl Checkpoints {
    #[cfg(test)]
    pub(crate) fn pending_count(&self) -> usize {
        self.0.lock().unwrap().pending.len()
    }
    fn ask(&self, mut question: Question) -> oneshot::Receiver<Decision> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.last += 1;
        question.id = state.last;
        let (reply, rx) = oneshot::channel();
        if state.shutdown {
            let _ = reply.send(Decision::Refuse);
        } else {
            state.pending.push_back(Pending { question, reply });
        }
        rx
    }
    pub(crate) fn shutdown(&self) {
        // A command may still be resolving its origin when shutdown starts.
        let pending = {
            let mut state = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.shutdown = true;
            std::mem::take(&mut state.pending)
        };
        for item in pending {
            let _ = item.reply.send(Decision::Refuse);
        }
    }
    pub fn current(&self) -> Option<Question> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.pending.retain(|p| !p.reply.is_closed());
        state.pending.front().map(|p| p.question.clone())
    }
    pub fn answer(&self, id: u64, decision: Decision) -> bool {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.pending.front().is_none_or(|p| p.question.id != id) {
            return false;
        }
        state
            .pending
            .pop_front()
            .is_some_and(|p| p.reply.send(decision).is_ok())
    }
    pub fn dismiss(&self, id: u64) -> bool {
        self.answer(id, Decision::Refuse)
    }
}

#[derive(Debug)]
pub struct SaveMark {
    pub needs_approval: bool,
    pub variant: bool,
    pub requested_only: bool,
}
/// Project-wide analysis at save time. Mark edits separately so saving another
/// field in the canvas never blesses a command imported from Git.
impl PersistenceService {
    pub fn command_marks(
        &self,
        project: &str,
        commands: &[Declaration],
    ) -> Result<Vec<SaveMark>, Error> {
        commands
            .iter()
            .map(|item| {
                Ok(SaveMark {
                    needs_approval: !self.command_approved(project, item)?,
                    requested_only: item.kind == Kind::Shell,
                    variant: commands.iter().any(|other| {
                        other
                            .command
                            .executable
                            .eq_ignore_ascii_case(&item.command.executable)
                            && other.command.args.first() == item.command.args.first()
                            && other.command.args != item.command.args
                    }),
                })
            })
            .collect()
    }
    pub fn command_approved(&self, project: &str, item: &Declaration) -> Result<bool, Error> {
        Ok(self.connection()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_settings WHERE key=?1 AND value='approved')",
            [item.key(project)],
            |r| r.get(0),
        )?)
    }
    pub fn save_local_command(&self, project: &str, item: &Declaration) -> Result<(), Error> {
        item.resolve(&self.build_root(project)?)?;
        self.remember(project, item)
    }
    fn remember(&self, project: &str, item: &Declaration) -> Result<(), Error> {
        self.connection()?.execute("INSERT OR REPLACE INTO runtime_settings(key,value,updated_at) VALUES(?1,'approved',?2)",rusqlite::params![item.key(project),chrono::Utc::now().to_rfc3339()])?;
        Ok(())
    }
    pub async fn run_declared(
        &self,
        project: &str,
        item: &Declaration,
        source: Option<&Path>,
        stop: &CancellationToken,
    ) -> Result<Output, Error> {
        if matches!(item.kind, Kind::Build | Kind::Format) {
            return Err(Error::Validation(
                "Declare and read all rewrite targets first.".into(),
            ));
        }
        let resolved = self.authorize_command(project, item, source, stop).await?;
        self.execute_command(project, item, resolved, stop).await
    }
    pub(crate) async fn authorize_command(
        &self,
        project: &str,
        item: &Declaration,
        source: Option<&Path>,
        stop: &CancellationToken,
    ) -> Result<Resolved, Error> {
        let provenance = source.map(|path| CommandSource::Definition {
            path: path.to_owned(),
            sha256: None,
        });
        self.authorize_command_from(project, item, provenance.as_ref(), stop)
            .await
    }
    /// [`Self::authorize_command`] for a grant whose source is known in full (`N100`).
    pub(crate) async fn authorize_command_from(
        &self,
        project: &str,
        item: &Declaration,
        source: Option<&CommandSource>,
        stop: &CancellationToken,
    ) -> Result<Resolved, Error> {
        let root = self.build_root(project)?;
        let resolved = item.resolve(&root)?;
        if !self.command_approved(project, item)? {
            let origin = root.clone();
            let source = source.cloned();
            let commit = tokio::task::spawn_blocking(move || match source {
                None => origin_commit(&origin, None),
                Some(CommandSource::Definition { path, sha256 }) => {
                    origin_commit_pinned(&origin, &path, sha256.as_deref())
                }
                // A definition the app stores has no commit to vouch for it.
                Some(CommandSource::Local) => None,
            })
            .await
            .ok()
            .flatten();
            let reply = self.host().commands.ask(Question {
                id: 0,
                text: item.text(),
                project: project.into(),
                commit,
                requested_only: resolved.requested_only(),
                interruption: None,
            });
            let choice = tokio::select! {biased;_=stop.cancelled()=>Decision::Refuse,answer=reply=>answer.unwrap_or(Decision::Refuse)};
            match choice {
                Decision::Approve => self.remember(project, item)?,
                Decision::Once => {}
                Decision::Refuse => return Err(Error::Cancelled("Command refused".into())),
            }
        }
        if self.host().closing() {
            return Err(Error::Cancelled("Closing".into()));
        }
        Ok(resolved)
    }
    pub(crate) async fn execute_command(
        &self,
        project: &str,
        item: &Declaration,
        resolved: Resolved,
        stop: &CancellationToken,
    ) -> Result<Output, Error> {
        let outcome = resolved
            .run(stop, breaker::DEFAULT_LIMIT, &configured_network())
            .await;
        if let Err(reason @ (TerminalError::ProcessGrowth(_) | TerminalError::Certificate)) =
            &outcome
        {
            // Do not return control to the requesting agent until the developer
            // has seen the stop. Acknowledgement never relaunches the command.
            let reply = self.host().commands.ask(Question {
                id: 0,
                text: item.text(),
                project: project.into(),
                commit: None,
                requested_only: false,
                interruption: Some(reason.to_string()),
            });
            tokio::select! {_=stop.cancelled()=>{},_=reply=>{}}
        }
        outcome.map_err(cli_error)
    }
}
/// Where a command grant comes from, for the developer's trust question (`N100`, `F28 3A`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandSource {
    /// A repository definition; `sha256` pins the revision that granted the command, so a
    /// working file that no longer holds that revision shows no commit.
    Definition {
        path: std::path::PathBuf,
        sha256: Option<String>,
    },
    /// A definition stored by the app, outside the repository.
    Local,
}

/// [`origin_commit`] for a pinned revision: the commit is shown only when the clean working file
/// still holds the revision the execution runs.
pub(crate) fn origin_commit_pinned(
    root: &Path,
    definition: &Path,
    sha256: Option<&str>,
) -> Option<String> {
    if let Some(expected) = sha256 {
        let bytes = std::fs::read(root.join(definition)).ok()?;
        if crate::orchestration::ContentSha256::of(&bytes).as_str() != expected {
            return None;
        }
    }
    origin_commit(root, Some(definition))
}

/// The commit the developer is asked to trust for a new command: the last one that changed the
/// definition granting it. A definition with uncommitted changes (or never committed) has no
/// such commit: the question then shows a local definition, never an unrelated `HEAD` (`N100`).
pub(crate) fn origin_commit(root: &Path, definition: Option<&Path>) -> Option<String> {
    let git = CoreGitRunner::from_system_path().ok()?;
    let mut args = vec!["--no-pager", "log", "-1", "--format=%H", "--"];
    if let Some(file) = definition {
        let path = file.to_str()?;
        let status = git
            .run(root, &["status", "--porcelain", "--", path], None, true)
            .ok()?;
        if !status.success || !status.stdout.iter().all(u8::is_ascii_whitespace) {
            return None;
        }
        args.push(path);
    }
    let out = git.run(root, &args, None, true).ok()?;
    let hash = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.success && matches!(hash.len(), 40 | 64) && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(hash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence_service::CreateProjectRequest;
    fn fixture() -> (tempfile::TempDir, PersistenceService, String, Declaration) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let service = PersistenceService::initialize(dir.path()).unwrap();
        let id = service
            .create_project(CreateProjectRequest {
                workspace_path: root.to_string_lossy().into_owned(),
                name: None,
            })
            .unwrap()
            .project
            .id;
        let item = Declaration {
            kind: Kind::Test,
            command: AllowedCommandV1 {
                executable: std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                args: vec!["--list".into()],
            },
        };
        (dir, service, id, item)
    }
    #[test]
    fn fingerprint_scope() {
        assert_eq!(
            fingerprint(" abc\n"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let (_d, s, id, mut item) = fixture();
        s.save_local_command(&id, &item).unwrap();
        assert!(!s.command_approved("other", &item).unwrap());
        item.kind = Kind::Build;
        assert!(!s.command_approved(&id, &item).unwrap());
        let mut other = item.clone();
        item.command.args = vec!["a b".into()];
        other.command.args = vec!["a".into(), "b".into()];
        assert_ne!(item.key(&id), other.key(&id));
    }
    #[test]
    fn variants_warn_on_save() {
        let (_d, s, id, item) = fixture();
        let mut other = item.clone();
        other.command.args.push("--all-features".into());
        let marks = s.command_marks(&id, &[item, other]).unwrap();
        assert!(marks.iter().all(|m| m.needs_approval && m.variant));
    }
    fn question() -> Question {
        Question {
            id: 0,
            text: "test".into(),
            project: "project".into(),
            commit: None,
            requested_only: false,
            interruption: None,
        }
    }
    #[test]
    fn f19_close_counts_work_and_back_preserves_the_pending_question() {
        use crate::host::close::CloseFlow;
        let (_dir, s, _, _) = fixture();
        let queue = &s.host().commands;
        let mut reply = queue.ask(question());
        let id = queue.current().unwrap().id;
        let flow = s.request_window_close(|| 3);
        assert_eq!(flow, CloseFlow::Confirm(3));
        assert!(s.host().closing());
        assert_eq!(flow.cancel(), CloseFlow::Cancel);
        assert_eq!(queue.current().unwrap().id, id);
        s.back_from_close();
        assert!(!s.host().closing());
        assert_eq!(queue.current().unwrap().id, id);
        assert!(queue.answer(id, Decision::Once));
        assert_eq!(reply.try_recv().unwrap(), Decision::Once);
    }
    #[test]
    fn f19_only_final_shutdown_refuses_all_questions() {
        use crate::host::close::CloseFlow;
        let (_dir, s, _, _) = fixture();
        let queue = &s.host().commands;
        let mut first = queue.ask(question());
        let mut second = queue.ask(question());
        assert_eq!(s.request_window_close(|| 0), CloseFlow::Close);
        assert_eq!(queue.pending_count(), 2);
        s.begin_host_shutdown();
        assert_eq!(first.try_recv().unwrap(), Decision::Refuse);
        assert_eq!(second.try_recv().unwrap(), Decision::Refuse);
        assert!(queue.current().is_none());
        assert_eq!(queue.ask(question()).try_recv().unwrap(), Decision::Refuse);
    }
    #[test]
    fn closing_rejects_and_advances() {
        let q = Checkpoints::default();
        let mut a = q.ask(question());
        let _b = q.ask(question());
        let id = q.current().unwrap().id;
        assert!(q.dismiss(id));
        assert_eq!(a.try_recv().unwrap(), Decision::Refuse);
        assert!(!q.answer(id, Decision::Approve));
        assert_ne!(id, q.current().unwrap().id);
    }
    async fn decide(s: &PersistenceService, id: &str, item: &Declaration, decision: Decision) {
        let stop = CancellationToken::new();
        let run = s.run_declared(id, item, None, &stop);
        let answer = async {
            loop {
                if let Some(q) = s.host().commands.current() {
                    assert!(s.host().commands.answer(q.id, decision));
                    break;
                }
                tokio::task::yield_now().await;
            }
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            tokio::join!(run, answer)
        })
        .await
        .unwrap();
        assert!(result.unwrap().success);
    }
    #[tokio::test]
    async fn run_once_is_ephemeral() {
        let (_d, s, id, item) = fixture();
        decide(&s, &id, &item, Decision::Once).await;
        assert!(!s.command_approved(&id, &item).unwrap());
    }
    #[tokio::test]
    async fn local_edit_and_approval_persist() {
        let (d, s, id, mut item) = fixture();
        decide(&s, &id, &item, Decision::Approve).await;
        drop(s);
        let s = PersistenceService::initialize(d.path()).unwrap();
        assert!(s.command_approved(&id, &item).unwrap());
        item.kind = Kind::Format;
        s.save_local_command(&id, &item).unwrap();
        assert!(s.command_approved(&id, &item).unwrap());
    }
    #[test]
    fn cleanup_and_shell_require_trust() {
        let (_d, s, id, mut item) = fixture();
        s.save_local_command(&id, &item).unwrap();
        for kind in [Kind::Cleanup, Kind::Shell] {
            item.kind = kind;
            let mark = s
                .command_marks(&id, &[item.clone()])
                .unwrap()
                .pop()
                .unwrap();
            assert!(mark.needs_approval);
            assert_eq!(mark.requested_only, kind == Kind::Shell);
        }
    }
}
