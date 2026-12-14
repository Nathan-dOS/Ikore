//! Monotonic elapsed time for host budgets. Civil timestamps still use UTC.
use std::{
    future::Future,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::time::Instant;

const GAP: Duration = Duration::from_secs(60);
const GRACE: Duration = Duration::from_secs(120);
static HOST: OnceLock<AwakeClock> = OnceLock::new();

#[derive(Debug)]
struct Sample {
    last: Instant,
    excluded: Duration,
    suspended: bool,
    resume_after: Option<Instant>,
}

#[derive(Debug, Clone)]
pub struct AwakeClock(Arc<Mutex<Sample>>);

impl Default for AwakeClock {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Sample {
            last: Instant::now(),
            excluded: Duration::ZERO,
            suspended: false,
            resume_after: None,
        })))
    }
}

#[derive(Clone, Copy)]
enum Event {
    Tick,
    Suspend,
    Resume,
}

impl AwakeClock {
    // Only the desktop installs a heartbeat. A standalone watchdog has no
    // observer to distinguish a long period of normal work from sleep.
    pub fn install() -> Self {
        HOST.get_or_init(Self::default).clone()
    }
    pub fn host() -> Option<Self> {
        HOST.get().cloned()
    }
    pub fn now(&self) -> Instant {
        self.observe(Event::Tick).0
    }
    pub fn suspend(&self) {
        self.observe(Event::Suspend);
    }
    pub fn resume(&self) {
        self.observe(Event::Resume);
    }
    pub fn admits(&self) -> bool {
        self.observe(Event::Tick).1
    }

    fn observe(&self, event: Event) -> (Instant, bool) {
        let mut s = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now().max(s.last);
        let delta = now - s.last;
        s.last = now;
        let jumped = delta > GAP;
        if s.suspended || jumped {
            s.excluded += delta;
        }
        let awake = now - s.excluded;
        if matches!(event, Event::Resume) || jumped {
            s.suspended = false;
            s.resume_after = Some(awake + GRACE);
        }
        if matches!(event, Event::Suspend) {
            s.suspended = true;
        }
        (
            awake,
            !s.suspended && s.resume_after.is_none_or(|at| awake >= at),
        )
    }
}

pub fn now() -> Instant {
    HOST.get().map_or_else(Instant::now, AwakeClock::now)
}
pub fn queue_ready() -> bool {
    HOST.get().is_none_or(AwakeClock::admits)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AwakeDeadline;

pub async fn timeout<F: Future>(budget: Duration, f: F) -> Result<F::Output, AwakeDeadline> {
    let deadline = now() + budget;
    tokio::pin!(f);
    loop {
        let remaining = deadline.saturating_duration_since(now());
        tokio::select! {
            biased;
            output=&mut f=>return Ok(output),
            _=tokio::time::sleep(remaining)=>if now()>=deadline { return Err(AwakeDeadline); },
        }
    }
}

/// The owner thread applies only transitions, including the final release.
#[derive(Default)]
pub struct PowerHold(bool);
impl PowerHold {
    pub fn update(&mut self, running: usize, enabled: bool, mut set: impl FnMut(bool) -> bool) {
        let requested = running > 0 && enabled;
        if requested != self.0 && set(requested) {
            self.0 = requested;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::advance;
    #[tokio::test(start_paused = true)]
    async fn suspend_excludes_two_hours() {
        let clock = AwakeClock::default();
        let limit = clock.now() + Duration::from_secs(1800);
        clock.suspend();
        advance(Duration::from_secs(7200)).await;
        clock.resume();
        assert_eq!(limit - clock.now(), Duration::from_secs(1800));
    }
    #[tokio::test(start_paused = true)]
    async fn missed_broadcast_threshold() {
        let clock = AwakeClock::default();
        let start = clock.now();
        advance(GAP).await;
        assert_eq!(clock.now() - start, GAP);
        advance(GAP + Duration::from_millis(1)).await;
        assert!(!clock.admits());
        assert_eq!(clock.now() - start, GAP);
    }
    #[tokio::test(start_paused = true)]
    async fn wake_defers_queue() {
        let clock = AwakeClock::default();
        clock.suspend();
        assert!(!clock.admits());
        clock.resume();
        for _ in 0..119 {
            advance(Duration::from_secs(1)).await;
            assert!(!clock.admits());
        }
        advance(Duration::from_secs(1)).await;
        assert!(clock.admits());
    }
    #[test]
    fn hold_only_while_running() {
        let mut calls = vec![];
        let mut hold = PowerHold::default();
        for n in [0, 1, 3, 1, 0, 0] {
            hold.update(n, true, |on| {
                calls.push(on);
                true
            });
        }
        assert_eq!(calls, [true, false]);
    }
    #[test]
    fn disabled_never_requests_power() {
        PowerHold::default().update(2, false, |_| panic!("unexpected power request"));
    }
}
