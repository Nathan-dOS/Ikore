use std::time::Duration;
use tokio::time::Instant;

impl crate::persistence_service::PersistenceService {
    pub fn request_window_close(&self, running: impl FnOnce() -> usize) -> CloseFlow {
        // Freeze admissions before counting. A close prompt is reversible.
        self.host().set_closing(true);
        CloseFlow::request(running())
    }
    pub fn back_from_close(&self) {
        self.host().set_closing(false);
        self.wake_scheduler();
    }
    pub(crate) fn begin_host_shutdown(&self) {
        self.host().set_closing(true);
        self.host().commands.shutdown();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CloseFlow {
    #[default]
    Open,
    Confirm(usize),
    Draining {
        deadline: Instant,
    },
    Close,
    Cancel,
}

impl CloseFlow {
    pub fn request(running: usize) -> Self {
        if running == 0 {
            Self::Close
        } else {
            Self::Confirm(running)
        }
    }
    pub fn prompt(self) -> Option<String> {
        if let Self::Confirm(n) = self {
            Some(format!(
                "{n} running execution(s). Closing cancels them and keeps files as they are."
            ))
        } else {
            None
        }
    }
    pub fn back_key(key: &str) -> bool {
        matches!(key, "enter" | "escape")
    }
    pub fn pause(now: Instant) -> Self {
        Self::Draining {
            deadline: now + Duration::from_secs(30),
        }
    }
    pub fn remaining(self, now: Instant) -> u64 {
        match self {
            Self::Draining { deadline } => deadline
                .saturating_duration_since(now)
                .as_millis()
                .div_ceil(1000) as u64,
            _ => 0,
        }
    }
    pub fn tick(self, now: Instant, running: usize) -> Self {
        match self {
            Self::Draining { .. } if running == 0 => Self::Close,
            Self::Draining { deadline } if now >= deadline => Self::Cancel,
            _ => self,
        }
    }
    pub fn cancel(self) -> Self {
        match self {
            Self::Confirm(_) | Self::Draining { .. } => Self::Cancel,
            _ => self,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_close() {
        assert_eq!(CloseFlow::request(0), CloseFlow::Close);
    }
    #[test]
    fn three_running_one_checkpoint() {
        let active = ["running", "running", "checkpoint", "running"]
            .iter()
            .filter(|v| **v == "running")
            .count();
        assert_eq!(
            CloseFlow::request(active).prompt().unwrap(),
            "3 running execution(s). Closing cancels them and keeps files as they are."
        );
    }
    #[test]
    fn back_is_default() {
        for key in ["enter", "escape"] {
            assert!(CloseFlow::back_key(key));
        }
        assert!(!CloseFlow::back_key("space"));
    }
    #[test]
    fn pause_deadline() {
        let now = Instant::now();
        let waiting = CloseFlow::pause(now);
        assert_eq!(waiting.remaining(now), 30);
        let last = now + Duration::from_millis(29_999);
        assert_eq!(waiting.remaining(last), 1);
        assert_eq!(waiting.tick(last, 1), waiting);
        assert_eq!(waiting.tick(last, 0), CloseFlow::Close);
        assert_eq!(
            waiting.tick(now + Duration::from_secs(30), 1),
            CloseFlow::Cancel
        );
    }
    #[test]
    fn cancel_all_now() {
        assert_eq!(CloseFlow::request(3).cancel(), CloseFlow::Cancel);
    }
}
