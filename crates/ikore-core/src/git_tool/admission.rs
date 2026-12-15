//! One ticket per conflicting operation. Non-locking reads bypass admission.
//! The process supervisor owns the permit until the child has actually exited.
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
    time::Duration,
};
use tokio::{sync::Notify, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Background,
    Requested,
    Focused,
}

// A host tool step can issue several plumbing commands. Propagate its origin
// through both admission layers, even if Tokio moves it to another thread.
tokio::task_local! {
    static ORIGIN: Priority;
}

pub(crate) async fn background<F: Future>(work: F) -> F::Output {
    ORIGIN.scope(Priority::Background, work).await
}

pub(super) fn current(default: Priority) -> Priority {
    ORIGIN.try_with(|priority| *priority).unwrap_or(default)
}

impl Priority {
    fn rank(self, elapsed: Duration) -> u64 {
        (self as u64 + elapsed.as_secs() / 15).min(Self::Focused as u64)
    }
}
#[derive(Default)]
struct State {
    busy: bool,
    ticket: u64,
    waiting: BTreeMap<u64, (Priority, Instant)>,
}
impl State {
    fn first(&self, now: Instant) -> Option<u64> {
        self.waiting
            .iter()
            .min_by_key(|(id, (priority, start))| {
                (
                    std::cmp::Reverse(priority.rank(now.saturating_duration_since(*start))),
                    **id,
                )
            })
            .map(|(id, _)| *id)
    }
}
#[derive(Default)]
pub struct GitQueue {
    state: Mutex<State>,
    changed: Notify,
}
#[must_use]
pub struct Permit {
    queue: Arc<GitQueue>,
    ticket: Option<u64>,
}
impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self
            .queue
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(id) = self.ticket {
            state.waiting.remove(&id);
        } else {
            state.busy = false;
        }
        drop(state);
        self.queue.changed.notify_waiters();
    }
}
impl GitQueue {
    pub fn waiting(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .waiting
            .len()
    }
    pub async fn acquire(self: &Arc<Self>, priority: Priority) -> Permit {
        let id = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.ticket += 1;
            let id = state.ticket;
            state.waiting.insert(id, (priority, Instant::now()));
            id
        };
        let mut permit = Permit {
            queue: Arc::clone(self),
            ticket: Some(id),
        };
        loop {
            let notified = self.changed.notified();
            {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                if !state.busy && state.first(Instant::now()) == Some(id) {
                    state.waiting.remove(&id);
                    state.busy = true;
                    permit.ticket = None;
                    return permit;
                }
            }
            notified.await;
        }
    }
    pub async fn command(
        self: &Arc<Self>,
        priority: Priority,
        optional_locks_disabled: bool,
    ) -> Option<Permit> {
        if optional_locks_disabled {
            None
        } else {
            Some(self.acquire(priority).await)
        }
    }
}
#[derive(Default)]
pub struct GitProjectLocks {
    by_project: Mutex<BTreeMap<String, Weak<GitQueue>>>,
}
impl GitProjectLocks {
    pub fn lock_for(&self, key: &str) -> Arc<GitQueue> {
        let mut registry = self
            .by_project
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        registry.retain(|_, q| q.strong_count() != 0);
        if let Some(q) = registry.get(key).and_then(Weak::upgrade) {
            return q;
        }
        let q = Arc::new(GitQueue::default());
        registry.insert(key.into(), Arc::downgrade(&q));
        q
    }
}
pub(super) fn for_checkout(cwd: &Path) -> Arc<GitQueue> {
    static QUEUES: OnceLock<GitProjectLocks> = OnceLock::new();
    let root = super::locks::directory(cwd).unwrap_or_else(|| cwd.to_owned());
    let key = root.canonicalize().unwrap_or(root);
    QUEUES
        .get_or_init(GitProjectLocks::default)
        .lock_for(&key.to_string_lossy())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn age_after_fifteen() {
        let t = Instant::now();
        let mut state = State::default();
        state.waiting.insert(1, (Priority::Background, t));
        state
            .waiting
            .insert(2, (Priority::Requested, t + Duration::from_secs(1)));
        assert_eq!(state.first(t + Duration::from_millis(14999)), Some(2));
        assert_eq!(state.first(t + Duration::from_secs(15)), Some(1));
    }
    #[test]
    fn requested_before_background() {
        let t = Instant::now();
        let mut s = State::default();
        s.waiting.insert(1, (Priority::Background, t));
        s.waiting.insert(2, (Priority::Requested, t));
        assert_eq!(s.first(t), Some(2));
    }
    #[tokio::test]
    async fn automation_priority_is_scoped_to_the_pipeline() {
        let automatic = background(async {
            tokio::task::yield_now().await;
            assert_eq!(current(Priority::Focused), Priority::Background);
            assert_eq!(current(Priority::Requested), Priority::Background);
        });
        let interactive = async {
            assert_eq!(current(Priority::Focused), Priority::Focused);
            assert_eq!(current(Priority::Requested), Priority::Requested);
        };
        tokio::join!(automatic, interactive);
        assert_eq!(current(Priority::Focused), Priority::Focused);
    }
    #[tokio::test]
    async fn optional_reads_bypass() {
        let q = Arc::new(GitQueue::default());
        let _held = q.acquire(Priority::Requested).await;
        assert!(q.command(Priority::Background, true).await.is_none());
    }
    #[tokio::test(start_paused = true)]
    async fn independent_projects() {
        let p = GitProjectLocks::default();
        let _guard = p.lock_for("one").acquire(Priority::Requested).await;
        let independent = p.lock_for("two").acquire(Priority::Requested).await;
        assert!(
            tokio::time::timeout(
                Duration::from_secs(1),
                p.lock_for("one").acquire(Priority::Focused)
            )
            .await
            .is_err()
        );
        drop(independent);
        assert_eq!(p.lock_for("one").waiting(), 0);
    }
    #[tokio::test(start_paused = true)]
    async fn timeout_keeps_slot() {
        let q = Arc::new(GitQueue::default());
        let slot = q.acquire(Priority::Requested).await;
        let (end, exit) = tokio::sync::oneshot::channel();
        let mut supervisor = tokio::spawn(async move {
            let _slot = slot;
            let _ = exit.await;
        });
        assert!(
            tokio::time::timeout(Duration::from_secs(1), &mut supervisor)
                .await
                .is_err()
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(1), q.acquire(Priority::Focused))
                .await
                .is_err()
        );
        end.send(()).unwrap();
        supervisor.await.unwrap();
        let _slot = q.acquire(Priority::Focused).await;
    }
}
