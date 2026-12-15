//! Cumulative Job Object accounting includes descendants that exit between samples.
use crate::{TerminalError, terminals::ProcessTreeJob};
pub const DEFAULT_LIMIT: u32 = 1_000;
#[cfg(any(windows, test))]
pub(crate) struct Growth {
    rate: u32,
    last: u32,
    span: u32,
    created: u32,
}
#[cfg(any(windows, test))]
impl Growth {
    pub(crate) fn new(rate: u32) -> Self {
        Self {
            rate,
            last: 1,
            span: 0,
            created: 0,
        }
    }
    fn interval(active: u32) -> u32 {
        if active > 0 { 5 } else { 30 }
    }
    pub(crate) fn sample(&mut self, total: u32, seconds: u32) -> Option<u32> {
        let added = total.saturating_sub(self.last);
        self.last = total;
        if seconds != 5 || added < self.rate * seconds {
            self.span = 0;
            self.created = 0;
            return None;
        }
        self.span += seconds;
        self.created += added;
        (self.span >= 10).then_some(self.created)
    }
}
#[cfg(windows)]
pub async fn watch(job: &ProcessTreeJob) -> TerminalError {
    let mut growth = Growth::new(40);
    let mut seconds = Growth::interval(1);
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(seconds.into())).await;
        let (total, active) = match job.counts() {
            Ok(v) => v,
            Err(e) => return e.into(),
        };
        if let Some(created) = growth.sample(total, seconds) {
            return TerminalError::ProcessGrowth(created);
        }
        seconds = Growth::interval(active);
    }
}
#[cfg(not(windows))]
pub async fn watch(_: &ProcessTreeJob) -> TerminalError {
    std::future::pending().await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sampling_tracks_activity() {
        assert_eq!((Growth::interval(0), Growth::interval(1)), (30, 5));
    }
    #[test]
    fn sustained_growth_pauses() {
        let mut g = Growth::new(40);
        assert_eq!(g.sample(201, 5), None);
        assert_eq!(g.sample(401, 5), Some(400));
        assert_eq!(
            TerminalError::ProcessGrowth(400).code(),
            "cli_process_growth"
        );
    }
    #[test]
    fn short_burst_is_not_sustained() {
        let mut g = Growth::new(40);
        for total in [501, 700, 900, 900] {
            assert_eq!(g.sample(total, 5), None);
        }
    }
}
