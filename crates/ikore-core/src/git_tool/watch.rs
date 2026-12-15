//! Fixed batch deadlines shared with the Sky HEAD watcher. Only path keys
//! and the last event kind are retained. Overflow requests a fresh snapshot.
use ikore_sky::git_branch::{HEAD_WATCHER_OVERFLOW_LIMIT, HeadEventBatcher};
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
};
const IGNORED: [&str; 12] = [
    ".git",
    "node_modules",
    "dist",
    "build",
    ".next",
    ".cache",
    "target",
    ".venv",
    "__pycache__",
    ".dart_tool",
    ".gradle",
    ".turbo",
];
pub fn ignored(relative: &str) -> bool {
    relative
        .split(['/', '\\'])
        .any(|segment| IGNORED.iter().any(|s| s.eq_ignore_ascii_case(segment)))
}
#[derive(Default)]
pub struct Batcher {
    timer: HeadEventBatcher,
    events: BTreeMap<String, String>,
    count: usize,
    idle_since: Option<u64>,
}
pub struct Batch {
    pub overflow: bool,
    pub events: BTreeMap<String, String>,
}
impl Batcher {
    pub fn push(&mut self, now: u64, path: &str, kind: &str) {
        if ignored(path) {
            return;
        }
        if self
            .idle_since
            .take()
            .is_some_and(|t| now.saturating_sub(t) >= 100)
        {
            self.timer.mark_idle();
        }
        // A single sentinel avoids the linear scan in the small HEAD path list.
        self.timer.push(now, PathBuf::new());
        self.count = self.count.saturating_add(1);
        if self.count <= HEAD_WATCHER_OVERFLOW_LIMIT {
            self.events.insert(path.into(), kind.into());
        } else {
            self.events.clear();
        }
    }
    pub fn poll(&mut self, now: u64) -> Option<Batch> {
        if self.deadline()? > now {
            return None;
        }
        let batch = self.timer.poll_ready(now)?;
        self.count = 0;
        self.idle_since = Some(now);
        Some(Batch {
            overflow: batch.overflow,
            events: std::mem::take(&mut self.events),
        })
    }
    pub(crate) fn deadline(&self) -> Option<u64> {
        self.timer.next_deadline_ms()
    }
}
#[derive(Default)]
pub(crate) struct Breaker {
    failures: VecDeque<u64>,
    restart: u64,
    next: u64,
    stable_from: u64,
}
impl Breaker {
    pub(crate) fn failure(&mut self, now: u64) {
        if now.saturating_sub(self.stable_from) >= 600_000 {
            *self = Self::default();
        }
        self.stable_from = now;
        self.failures
            .retain(|time| now.saturating_sub(*time) <= 120_000);
        self.failures.push_back(now);
        if self.failures.len() >= 3 {
            self.failures.clear();
            let pause = self.next.max(300_000);
            self.restart = now.saturating_add(pause);
            self.stable_from = self.restart;
            self.next = (pause * 2).min(3_600_000);
        }
    }
    pub(crate) fn ready(&self, now: u64) -> bool {
        now >= self.restart
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_batch() {
        let mut b = Batcher::default();
        b.push(10, "a", "create");
        b.push(84, "a", "save");
        assert!(b.poll(84).is_none());
        assert_eq!(b.poll(85).unwrap().events["a"], "save");
    }
    #[test]
    fn fixed_cadence() {
        let mut b = Batcher::default();
        b.push(0, "a", "save");
        b.poll(75).unwrap();
        b.push(75, "b", "save");
        for i in 76..175 {
            b.push(i, "b", "save");
            assert!(b.poll(i).is_none());
        }
        assert!(b.poll(175).is_some());
    }
    #[test]
    fn overflow_boundary() {
        for count in [5000, 5001] {
            let mut b = Batcher::default();
            for _ in 0..count {
                b.push(0, "same", "save");
            }
            assert_eq!(b.poll(75).unwrap().overflow, count == 5001);
        }
    }
    #[test]
    fn ignored_components() {
        for name in IGNORED {
            assert!(ignored(&format!("code/{name}/nested.rs")));
        }
        assert!(!ignored("builder/index.rs"));
        assert!(!ignored("a/.github/task.yml"));
    }
    fn trip(b: &mut Breaker, t: u64) {
        for _ in 0..3 {
            b.failure(t);
        }
    }
    #[test]
    fn third_failure() {
        let mut b = Breaker::default();
        b.failure(0);
        b.failure(40_000);
        b.failure(120_001);
        assert!(b.ready(120_001));
        b.failure(120_002);
        assert!(!b.ready(420_001));
        assert!(b.ready(420_002));
    }
    #[test]
    fn backoff_ceiling() {
        let mut b = Breaker::default();
        let mut t = 0;
        for minutes in [5, 10, 20, 40, 60, 60] {
            trip(&mut b, t);
            t += minutes * 60_000;
            assert_eq!(b.restart, t);
        }
    }
    #[test]
    fn stable_reset() {
        let mut b = Breaker::default();
        trip(&mut b, 0);
        trip(&mut b, 900_000);
        assert_eq!(b.restart, 1_200_000);
    }
}
