//! A small worker pool whose jobs can also be claimed by the waiting thread.

use std::any::Any;
use std::collections::VecDeque;
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

type Work<T> = Box<dyn FnOnce() -> T + Send>;

/// A job that panicked; the message is kept for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobPanic {
    /// Text of the panic payload, when it was a string.
    pub message: String,
}

impl fmt::Display for JobPanic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "native job panicked: {}", self.message)
    }
}

impl std::error::Error for JobPanic {}

impl JobPanic {
    fn from_payload(payload: Box<dyn Any + Send>) -> Self {
        let message = payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "non-string panic payload".to_owned());
        Self { message }
    }
}

enum State<T> {
    Queued(Work<T>),
    Running,
    Done(Result<T, JobPanic>),
    Released,
}

struct Slot<T> {
    state: Mutex<State<T>>,
    finished: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Jobs run under catch_unwind outside the lock, so poisoning only follows a
    // panic in this module's own bookkeeping; the state is still consistent.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn execute<T>(work: Work<T>) -> Result<T, JobPanic> {
    catch_unwind(AssertUnwindSafe(work)).map_err(JobPanic::from_payload)
}

impl<T> Slot<T> {
    /// Takes the job if nobody has started it yet.
    fn claim(&self) -> Option<Work<T>> {
        let mut state = lock(&self.state);
        match std::mem::replace(&mut *state, State::Running) {
            State::Queued(work) => Some(work),
            other => {
                *state = other;
                None
            }
        }
    }

    fn complete(&self, result: Result<T, JobPanic>) {
        let mut state = lock(&self.state);
        if matches!(*state, State::Running) {
            *state = State::Done(result);
        }
        self.finished.notify_all();
    }
}

trait Runnable: Send + Sync {
    /// Runs the job on a worker unless the owner already claimed or released it.
    fn run(&self) -> bool;
}

impl<T: Send> Runnable for Slot<T> {
    fn run(&self) -> bool {
        match self.claim() {
            Some(work) => {
                self.complete(execute(work));
                true
            }
            None => false,
        }
    }
}

struct Queue {
    jobs: VecDeque<Arc<dyn Runnable>>,
    shutdown: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    available: Condvar,
    executed: AtomicU64,
}

/// Fixed set of worker threads that run submitted closures in FIFO order.
///
/// A pool with zero workers is the sequential reference mode: jobs stay queued
/// and run on the thread that joins them.
pub struct WorkerPool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

impl fmt::Debug for WorkerPool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkerPool")
            .field("workers", &self.workers.len())
            .finish()
    }
}

impl WorkerPool {
    /// Starts `workers` threads; zero selects sequential execution.
    pub fn new(workers: usize) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                jobs: VecDeque::new(),
                shutdown: false,
            }),
            available: Condvar::new(),
            executed: AtomicU64::new(0),
        });
        let workers = (0..workers)
            .map(|index| {
                let shared = Arc::clone(&shared);
                thread::Builder::new()
                    .name(format!("oh-native-{index}"))
                    .spawn(move || worker_loop(&shared))
                    .expect("cannot start native worker thread")
            })
            .collect();
        Self { shared, workers }
    }

    /// Starts the worker count chosen by `OPENHOOD_NATIVE_THREADS`.
    pub fn from_env() -> Self {
        Self::new(super::configured_workers())
    }

    /// Returns the number of worker threads; zero means sequential mode.
    pub fn workers(&self) -> usize {
        self.workers.len()
    }

    /// Returns whether jobs run only on joining threads.
    pub fn is_sequential(&self) -> bool {
        self.workers.is_empty()
    }

    /// Returns how many jobs worker threads have executed so far.
    pub fn executed_by_workers(&self) -> u64 {
        self.shared.executed.load(Ordering::Relaxed)
    }

    /// Queues a closure and returns the handle that owns its result.
    pub fn submit<T, F>(&self, work: F) -> JobHandle<T>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let slot = Arc::new(Slot {
            state: Mutex::new(State::Queued(Box::new(work))),
            finished: Condvar::new(),
        });
        if !self.is_sequential() {
            let runnable: Arc<dyn Runnable> = slot.clone();
            lock(&self.shared.queue).jobs.push_back(runnable);
            self.shared.available.notify_one();
        }
        JobHandle { slot: Some(slot) }
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        lock(&self.shared.queue).shutdown = true;
        self.shared.available.notify_all();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn worker_loop(shared: &Shared) {
    loop {
        let job = {
            let mut queue = lock(&shared.queue);
            loop {
                if let Some(job) = queue.jobs.pop_front() {
                    break job;
                }
                if queue.shutdown {
                    return;
                }
                queue = shared
                    .available
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        if job.run() {
            shared.executed.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Owner of one submitted job's result.
///
/// Dropping an unstarted handle cancels the job.
pub struct JobHandle<T> {
    slot: Option<Arc<Slot<T>>>,
}

impl<T> fmt::Debug for JobHandle<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JobHandle")
            .field("finished", &self.is_finished())
            .finish()
    }
}

impl<T> JobHandle<T> {
    /// Returns whether the result is ready without blocking.
    pub fn is_finished(&self) -> bool {
        self.slot
            .as_ref()
            .is_some_and(|slot| matches!(*lock(&slot.state), State::Done(_)))
    }

    /// Returns the result, running the job here if no worker has started it.
    pub fn join(mut self) -> Result<T, JobPanic> {
        let slot = self.slot.take().expect("job handle already joined");
        if let Some(work) = slot.claim() {
            let result = execute(work);
            *lock(&slot.state) = State::Released;
            return result;
        }
        let mut state = lock(&slot.state);
        loop {
            match std::mem::replace(&mut *state, State::Released) {
                State::Done(result) => return result,
                State::Running => {
                    *state = State::Running;
                    state = slot
                        .finished
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                State::Queued(_) | State::Released => {
                    unreachable!("job state changed while its owner held the handle")
                }
            }
        }
    }
}

impl<T> Drop for JobHandle<T> {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            let mut state = lock(&slot.state);
            if matches!(*state, State::Queued(_) | State::Done(_)) {
                *state = State::Released;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::WorkerPool;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn sequential_pool_runs_jobs_on_join() {
        let pool = WorkerPool::new(0);
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let handle = pool.submit(move || counter.fetch_add(1, Ordering::SeqCst) + 41);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(handle.join(), Ok(41));
        assert_eq!(pool.executed_by_workers(), 0);
    }

    #[test]
    fn workers_return_every_result() {
        let pool = WorkerPool::new(3);
        let handles: Vec<_> = (0..200u64).map(|n| pool.submit(move || n * n)).collect();
        let total: u64 = handles.into_iter().map(|h| h.join().unwrap()).sum::<u64>();
        assert_eq!(total, (0..200u64).map(|n| n * n).sum::<u64>());
    }

    #[test]
    fn panics_are_reported_to_the_owner() {
        for workers in [0, 2] {
            let pool = WorkerPool::new(workers);
            let handle = pool.submit(|| -> u32 { panic!("bad route") });
            assert_eq!(handle.join().unwrap_err().message, "bad route");
            assert_eq!(pool.submit(|| 7).join(), Ok(7));
        }
    }

    #[test]
    fn dropped_handles_cancel_unstarted_jobs() {
        let pool = WorkerPool::new(0);
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        drop(pool.submit(move || counter.fetch_add(1, Ordering::SeqCst)));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
}
