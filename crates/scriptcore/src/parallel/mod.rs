//! Parallel execution of heavy native work with deterministic delivery.
//!
//! The managed game code observes native results only through calls it makes
//! on the simulation thread. This module lets the engine compute those results
//! on worker threads while keeping every managed-visible outcome identical to a
//! single-threaded run:
//!
//! - [`TickJobs`] delivers asynchronous results at a fixed simulation tick and in
//!   submission order, no matter which worker finishes first.
//! - [`Speculation`] starts pure computations ahead of a synchronous call (route
//!   planning once destinations are known, resource decoding by prediction) and
//!   hands the result over only when the call arrives with the same inputs.
//! - [`QueryCache`] memoizes world queries and drops entries when a
//!   [`WorldGenerations`] scope they depend on changes.
//! - [`EventJournal`] records the observable event stream so a sequential and a
//!   parallel run of the same scenario can be compared entry by entry.
//!
//! The worker count comes from `OPENHOOD_NATIVE_THREADS`. A value of `0` or `1`
//! selects the sequential reference mode: every job runs on the thread that
//! first needs its result, exactly where the original engine would compute it.

mod cache;
mod jobs;
mod journal;
mod pool;
mod speculate;

pub use cache::{CacheStats, QueryCache, Scope, WorldGenerations};
pub use jobs::{TickJobs, Ticket};
pub use journal::{Divergence, EventJournal, JournalEntry};
pub use pool::{JobHandle, JobPanic, WorkerPool};
pub use speculate::{Speculation, SpeculationStats};

use std::num::NonZeroUsize;
use std::thread;

/// Environment variable that selects the number of native worker threads.
pub const THREADS_VARIABLE: &str = "OPENHOOD_NATIVE_THREADS";

/// Upper bound for the default worker count.
const DEFAULT_MAX_WORKERS: usize = 8;

/// Returns the worker count requested by `OPENHOOD_NATIVE_THREADS`.
///
/// `0` and `1` both mean sequential execution and return `0`. A missing or
/// unparsable value selects one worker per available core minus the simulation
/// thread, capped at eight.
pub fn configured_workers() -> usize {
    workers_from(std::env::var(THREADS_VARIABLE).ok().as_deref())
}

fn workers_from(value: Option<&str>) -> usize {
    match value
        .map(str::trim)
        .and_then(|text| text.parse::<usize>().ok())
    {
        Some(0 | 1) => 0,
        Some(count) => count,
        None => thread::available_parallelism()
            .map_or(1, NonZeroUsize::get)
            .saturating_sub(1)
            .min(DEFAULT_MAX_WORKERS),
    }
}

#[cfg(test)]
mod tests {
    use super::workers_from;

    #[test]
    fn zero_and_one_select_sequential_mode() {
        assert_eq!(workers_from(Some("0")), 0);
        assert_eq!(workers_from(Some(" 1 ")), 0);
        assert_eq!(workers_from(Some("6")), 6);
        assert!(workers_from(None) <= 8);
        assert_eq!(workers_from(Some("many")), workers_from(None));
    }
}
