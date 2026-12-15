//! Per-host queues. An occupancy permit bounds both active and waiting
//! calls. Tokio's FIFO execution semaphore hands slots to the oldest waiter.
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

// Worst measured case in quality/f28-1b-m4-host-2026-12-14.json
// (30 clients × 6 outstanding requests, one host writer).
pub const WRITE_DEPTH: usize = 180;
pub const WAIT: Duration = Duration::from_millis(2_000);
#[derive(Clone, Debug)]
pub struct Queue {
    slots: Arc<Semaphore>,
    capacity: Arc<Semaphore>,
    timeout: Duration,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Busy {
    Full,
    Timeout,
}
#[must_use]
#[derive(Debug)]
pub struct Permit {
    _slot: OwnedSemaphorePermit,
    _capacity: OwnedSemaphorePermit,
}
impl Queue {
    pub fn new(active: usize, depth: usize, timeout: Duration) -> Self {
        Self {
            slots: Arc::new(Semaphore::new(active)),
            capacity: Arc::new(Semaphore::new(active + depth)),
            timeout,
        }
    }
    pub async fn enter(&self) -> Result<Permit, Busy> {
        let capacity = self
            .capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| Busy::Full)?;
        let slot = tokio::time::timeout(self.timeout, self.slots.clone().acquire_owned())
            .await
            .map_err(|_| Busy::Timeout)?
            .map_err(|_| Busy::Full)?;
        Ok(Permit {
            _slot: slot,
            _capacity: capacity,
        })
    }
}
#[derive(Debug)]
pub struct Families {
    pub writes: Queue,
    pub commands: Queue,
    pub queries: Queue,
}
impl Default for Families {
    fn default() -> Self {
        Self {
            writes: Queue::new(1, WRITE_DEPTH, WAIT),
            commands: Queue::new(2, 16, WAIT),
            queries: Queue::new(4, 16, WAIT),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn families_are_independent() {
        let host = Families::default();
        let _writer = host.writes.enter().await.unwrap();
        let _jobs = [
            host.commands.enter().await.unwrap(),
            host.commands.enter().await.unwrap(),
        ];
        let _query = host.queries.enter().await.unwrap();
        assert_eq!(host.writes.slots.available_permits(), 0);
        assert_eq!(host.commands.slots.available_permits(), 0);
        assert_eq!(host.queries.slots.available_permits(), 3);
    }
    #[tokio::test(start_paused = true)]
    async fn bounded_queue_deadline() {
        let q = Queue::new(1, 1, WAIT);
        let held = q.enter().await.unwrap();
        let mut pending = Box::pin(q.enter());
        assert!(futures::poll!(&mut pending).is_pending());
        assert_eq!(q.enter().await.unwrap_err(), Busy::Full);
        drop(pending);
        let mut pending = Box::pin(q.enter());
        assert!(futures::poll!(&mut pending).is_pending());
        tokio::time::advance(WAIT).await;
        assert_eq!(pending.await.unwrap_err(), Busy::Timeout);
        drop(held);
        let _again = q.enter().await.unwrap();
    }
}
