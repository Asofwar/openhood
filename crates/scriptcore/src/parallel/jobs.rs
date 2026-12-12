//! Asynchronous native results released on a fixed simulation tick.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::pool::{JobHandle, JobPanic, WorkerPool};

/// Identifier of a submitted job, increasing in submission order.
pub type Ticket = u64;

struct Pending<T> {
    due: u64,
    handle: JobHandle<T>,
}

/// Jobs whose results become visible at `submit tick + delay`, in ticket order.
///
/// Visibility depends only on the simulation clock, never on when a worker
/// finished. If a due result is not ready yet, the simulation thread waits for
/// it (or runs it itself), so a slow machine changes frame time but not the
/// order or tick in which scripts see results.
pub struct TickJobs<T> {
    pool: Arc<WorkerPool>,
    next: Ticket,
    pending: BTreeMap<Ticket, Pending<T>>,
}

impl<T: Send + 'static> TickJobs<T> {
    /// Creates an empty queue that runs jobs on `pool`.
    pub fn new(pool: Arc<WorkerPool>) -> Self {
        Self {
            pool,
            next: 1,
            pending: BTreeMap::new(),
        }
    }

    /// Submits `work` at tick `now`; its result is due at `now + delay`.
    pub fn submit<F>(&mut self, now: u64, delay: u64, work: F) -> Ticket
    where
        F: FnOnce() -> T + Send + 'static,
    {
        let ticket = self.next;
        self.next += 1;
        let handle = self.pool.submit(work);
        self.pending.insert(
            ticket,
            Pending {
                due: now.saturating_add(delay),
                handle,
            },
        );
        ticket
    }

    /// Returns the tick at which `ticket` becomes visible, if it is pending.
    pub fn due_tick(&self, ticket: Ticket) -> Option<u64> {
        self.pending.get(&ticket).map(|pending| pending.due)
    }

    /// Returns the number of pending jobs.
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    /// Returns whether no job is pending.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Returns the result of `ticket` if it is due at `now`, waiting if needed.
    ///
    /// Before the due tick this returns `None` even when a worker already
    /// finished, so polling scripts observe the same answer in every mode.
    pub fn take_if_due(&mut self, ticket: Ticket, now: u64) -> Option<Result<T, JobPanic>> {
        if self.pending.get(&ticket)?.due > now {
            return None;
        }
        self.take_now(ticket)
    }

    /// Returns the result of `ticket` immediately, for a caller that blocks on it.
    pub fn take_now(&mut self, ticket: Ticket) -> Option<Result<T, JobPanic>> {
        self.pending
            .remove(&ticket)
            .map(|pending| pending.handle.join())
    }

    /// Removes every job due at `now` and returns the results in ticket order.
    pub fn drain_due(&mut self, now: u64) -> Vec<(Ticket, Result<T, JobPanic>)> {
        let due: Vec<Ticket> = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.due <= now)
            .map(|(ticket, _)| *ticket)
            .collect();
        due.into_iter()
            .filter_map(|ticket| self.take_now(ticket).map(|result| (ticket, result)))
            .collect()
    }

    /// Cancels a pending job; an unstarted job never runs.
    pub fn cancel(&mut self, ticket: Ticket) -> bool {
        self.pending.remove(&ticket).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::TickJobs;
    use crate::parallel::WorkerPool;
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    fn delivery(workers: usize) -> Vec<(u64, u64, u64)> {
        let mut jobs = TickJobs::new(Arc::new(WorkerPool::new(workers)));
        let mut seen = Vec::new();
        for tick in 0..12u64 {
            for n in 0..5u64 {
                // Later jobs finish first, so completion order differs from ticket order.
                let sleep = (5 - n) * 200;
                jobs.submit(tick, 1 + n % 3, move || {
                    thread::sleep(Duration::from_micros(sleep));
                    tick * 100 + n
                });
            }
            for (ticket, value) in jobs.drain_due(tick) {
                seen.push((tick, ticket, value.unwrap()));
            }
        }
        seen
    }

    #[test]
    fn delivery_matches_the_sequential_reference() {
        let reference = delivery(0);
        assert!(!reference.is_empty());
        assert_eq!(delivery(4), reference);
        assert!(reference.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn results_stay_hidden_until_due() {
        let mut jobs = TickJobs::new(Arc::new(WorkerPool::new(2)));
        let ticket = jobs.submit(10, 2, || 5u8);
        thread::sleep(Duration::from_millis(5));
        assert!(jobs.take_if_due(ticket, 11).is_none());
        assert_eq!(jobs.due_tick(ticket), Some(12));
        assert_eq!(jobs.take_if_due(ticket, 12), Some(Ok(5)));
        assert!(jobs.is_empty());
    }

    #[test]
    fn cancelled_jobs_are_not_delivered() {
        let mut jobs = TickJobs::new(Arc::new(WorkerPool::new(0)));
        let first = jobs.submit(0, 0, || 1);
        let second = jobs.submit(0, 0, || 2);
        assert!(jobs.cancel(first));
        assert_eq!(jobs.drain_due(0), vec![(second, Ok(2))]);
    }
}
