//! Hands a single scheduler permit to cooperative worker threads.

use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use std::{error::Error, fmt};

use crate::scheduler::{CreatedWorker, FirstPermit, Phase, ScheduleError, Scheduler, TaskId};

/// Failure to transition a scheduled worker.
#[derive(Debug, PartialEq, Eq)]
pub enum TaskRuntimeError {
    Scheduler(ScheduleError),
    Poisoned,
}

impl fmt::Display for TaskRuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scheduler(error) => fmt::Display::fmt(error, formatter),
            Self::Poisoned => formatter.write_str("task runtime state lock is poisoned"),
        }
    }
}

impl Error for TaskRuntimeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Scheduler(error) => Some(error),
            Self::Poisoned => None,
        }
    }
}

impl From<ScheduleError> for TaskRuntimeError {
    fn from(error: ScheduleError) -> Self {
        Self::Scheduler(error)
    }
}

type Result<T> = std::result::Result<T, TaskRuntimeError>;

/// A shared scheduler driven by one engine loop.
#[derive(Clone)]
pub struct TaskRuntime {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    scheduler: Scheduler,
    registrations: BTreeMap<TaskId, Registration>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Registration {
    Active,
    Cancelled,
}

impl Shared {
    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.state.lock().map_err(|_| TaskRuntimeError::Poisoned)
    }

    fn wait_for_permit(&self, id: TaskId, mut state: MutexGuard<'_, State>) -> Result<bool> {
        #[cfg(feature = "tracy")]
        let mut span = None;
        while state.registrations.get(&id) == Some(&Registration::Active)
            && state.scheduler.running() != Some(id)
        {
            // The collector can attach after a worker starts sleeping. Once connected,
            // keep one zone across notifications intended for other workers.
            #[cfg(feature = "tracy")]
            if span.is_none() {
                span = wait_span("oh-scripthost::worker_permit_wait");
            }
            state = self
                .changed
                .wait(state)
                .map_err(|_| TaskRuntimeError::Poisoned)?;
        }
        Ok(state.scheduler.running() == Some(id))
    }
}

#[cfg(feature = "tracy")]
fn wait_span(name: &'static str) -> Option<tracy_client::Span> {
    if !tracy_client::Client::is_connected() {
        return None;
    }
    tracy_client::Client::running().map(|client| client.span_alloc(Some(name), name, file!(), 0, 0))
}

impl TaskRuntime {
    /// Creates the runtime at an absolute simulation tick.
    pub fn new(now: u64) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    scheduler: Scheduler::new(now),
                    registrations: BTreeMap::new(),
                }),
                changed: Condvar::new(),
            }),
        }
    }

    /// Queues a task and issues its unique worker token.
    pub fn register(&self, id: TaskId) -> Result<TaskWorker> {
        self.register_worker(id, FirstPermit::Queued)
    }

    /// Reserves a worker for the specified phase without dispatching another task.
    pub fn register_worker(&self, id: TaskId, permit: FirstPermit) -> Result<TaskWorker> {
        let mut state = self.shared.lock()?;
        if state.registrations.contains_key(&id) {
            return Err(ScheduleError::DuplicateTask(id).into());
        }
        state.scheduler.register(id, permit)?;
        state.registrations.insert(id, Registration::Active);
        Ok(TaskWorker {
            shared: self.shared.clone(),
            id,
            retired: false,
        })
    }

    /// Returns the simulation tick last reached by dispatch.
    pub fn now(&self) -> Result<u64> {
        Ok(self.shared.lock()?.scheduler.now())
    }

    /// Sample the pending permit and current time under the same scheduler lock.
    pub fn suspension(&self, id: TaskId) -> Result<Option<crate::scheduler::Suspension>> {
        Ok(self.shared.lock()?.scheduler.suspension(id))
    }

    /// Readmits deferred workers at the current simulation tick.
    pub fn begin_pass(&self) -> Result<()> {
        self.shared.lock()?.scheduler.begin_pass()?;
        Ok(())
    }

    /// Publish the simulator tables at the beginning of a pass. The callback
    /// must only touch the tables, never this runtime or managed code.
    pub fn publish_created(
        &self,
        publish: impl FnOnce(&BTreeMap<TaskId, CreatedWorker>) -> Option<Vec<TaskId>>,
    ) -> Result<()> {
        self.shared
            .lock()?
            .scheduler
            .publish_created(Phase::Pass, publish)?;
        Ok(())
    }

    /// Grants at most one permit through the inclusive simulation horizon.
    ///
    /// Returns immediately. If a worker already holds the permit, the scheduler
    /// rejects the dispatch until that worker reports its next transition.
    pub fn dispatch(&self, through: u64) -> Result<Option<TaskId>> {
        self.dispatch_with_tick(through, |_| true)
    }

    /// Publishes the selected deadline or idle tick before committing dispatch.
    ///
    /// The callback runs under the scheduler lock and must not reenter this
    /// runtime. Returning false leaves the clock and worker permits unchanged.
    pub fn dispatch_with_tick(
        &self,
        through: u64,
        publish_tick: impl FnOnce(u64) -> bool,
    ) -> Result<Option<TaskId>> {
        self.dispatch_simulator(
            through,
            |workers| workers.is_empty().then(Vec::new),
            publish_tick,
        )
    }

    /// Complete PendingAdds before selecting a new tick. A created worker may
    /// be due earlier than both the next sleeper and the requested horizon.
    /// Both callbacks run under the scheduler lock and must not reenter it.
    pub fn dispatch_simulator(
        &self,
        through: u64,
        publish_objects: impl FnOnce(&BTreeMap<TaskId, CreatedWorker>) -> Option<Vec<TaskId>>,
        publish_tick: impl FnOnce(u64) -> bool,
    ) -> Result<Option<TaskId>> {
        let mut state = self.shared.lock()?;
        if state.scheduler.crosses_tick(through) {
            state
                .scheduler
                .publish_created(Phase::Tick, publish_objects)?;
        }
        let task = state.scheduler.dispatch_with_tick(through, publish_tick)?;
        drop(state);
        if task.is_some() {
            self.shared.changed.notify_all();
        }
        Ok(task)
    }

    /// Waits until the current permit is released or the wall-clock timeout expires.
    /// This wait never advances simulation time.
    pub fn wait_until_idle(&self, timeout: Duration) -> Result<bool> {
        let state = self.shared.lock()?;
        if state.scheduler.running().is_none() {
            return Ok(true);
        }
        if timeout.is_zero() {
            return Ok(false);
        }
        let (state, _) = {
            #[cfg(feature = "tracy")]
            let _span = wait_span("oh-scripthost::driver_idle_wait");
            self.shared
                .changed
                .wait_timeout_while(state, timeout, |state| state.scheduler.running().is_some())
                .map_err(|_| TaskRuntimeError::Poisoned)?
        };
        Ok(state.scheduler.running().is_none())
    }

    /// Queues a suspended task at the current simulation tick.
    pub fn wake(&self, id: TaskId) -> Result<bool> {
        Ok(self.shared.lock()?.scheduler.wake(id)?)
    }

    /// Queues the existing indefinite waiter after its remaining simulation ticks.
    ///
    /// Returns false unless the registered worker is waiting for an explicit wake.
    pub fn resume_after(&self, id: TaskId, remaining_ticks: u64) -> Result<bool> {
        Ok(self
            .shared
            .lock()?
            .scheduler
            .resume_after(id, remaining_ticks)?)
    }

    /// Cancels a task without an active permit and releases its blocked worker.
    /// The ID becomes reusable when that worker token is dropped.
    pub fn cancel(&self, id: TaskId) -> Result<bool> {
        let mut state = self.shared.lock()?;
        let cancelled = state.scheduler.cancel(id)?;
        if cancelled {
            state.registrations.insert(id, Registration::Cancelled);
            self.shared.changed.notify_all();
        }
        Ok(cancelled)
    }
}

/// Unique registration token that can be moved to a worker thread.
///
/// Dropping it before startup withdraws the registration.
pub struct TaskWorker {
    shared: Arc<Shared>,
    id: TaskId,
    retired: bool,
}

impl TaskWorker {
    /// Blocks this worker until its first permit, or returns `None` on cancellation.
    pub fn wait_for_start(self) -> Result<Option<RunningTask>> {
        let granted = self.shared.wait_for_permit(self.id, self.shared.lock()?)?;
        Ok(granted.then(|| RunningTask {
            worker: self,
            thread: PhantomData,
        }))
    }
}

impl Drop for TaskWorker {
    fn drop(&mut self) {
        if self.retired {
            return;
        }
        if let Ok(mut state) = self.shared.lock() {
            if state.scheduler.running() == Some(self.id) {
                let _ = state.scheduler.finish(self.id);
            } else {
                let _ = state.scheduler.cancel(self.id);
            }
            state.registrations.remove(&self.id);
        }
        self.shared.changed.notify_all();
    }
}

/// A cooperative task on the thread that received its permit.
///
/// Dropping the task releases any outstanding permit and registration.
pub struct RunningTask {
    worker: TaskWorker,
    thread: PhantomData<Rc<()>>,
}

impl RunningTask {
    /// Returns this task's identifier.
    pub fn id(&self) -> TaskId {
        self.worker.id
    }

    /// Suspends the calling worker until its deadline is dispatched.
    /// Returns false if the task was cancelled while suspended.
    pub fn sleep(&mut self, delay: u64) -> Result<bool> {
        self.suspend(|scheduler, id| scheduler.sleep(id, delay))
    }

    /// Blocks until a permit is dispatched in a subsequent pass.
    /// Returns false if the worker is cancelled before resuming.
    pub fn yield_until_next_pass(&mut self) -> Result<bool> {
        self.suspend(Scheduler::yield_until_next_pass)
    }

    /// Suspends the calling worker until an explicit wake is dispatched.
    /// Returns false if the task was cancelled while suspended.
    pub fn wait(&mut self) -> Result<bool> {
        self.suspend(Scheduler::wait)
    }

    /// Releases the permit during an external operation and reacquires it on dispatch.
    /// Ordinary wakes cannot substitute for the operation. Cancellation discards its result.
    pub fn external<T>(&mut self, operation: impl FnOnce() -> T) -> Result<Option<T>> {
        let shared = &self.worker.shared;
        let id = self.id();
        {
            let mut state = shared.lock()?;
            state.scheduler.wait_for_external(id)?;
            shared.changed.notify_all();
        }
        let result = operation();
        let mut state = shared.lock()?;
        if !state.scheduler.complete_external(id)? {
            return Ok(None);
        }
        shared.changed.notify_all();
        Ok(shared.wait_for_permit(id, state)?.then_some(result))
    }

    /// Completes a task that currently holds the permit.
    pub fn finish(mut self) -> Result<()> {
        let mut state = self.worker.shared.lock()?;
        state.scheduler.finish(self.worker.id)?;
        state.registrations.remove(&self.worker.id);
        self.worker.retired = true;
        self.worker.shared.changed.notify_all();
        Ok(())
    }

    fn suspend(
        &mut self,
        transition: impl FnOnce(&mut Scheduler, TaskId) -> std::result::Result<(), ScheduleError>,
    ) -> Result<bool> {
        let shared = &self.worker.shared;
        let mut state = shared.lock()?;
        transition(&mut state.scheduler, self.worker.id)?;
        shared.changed.notify_all();
        shared.wait_for_permit(self.worker.id, state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::{sync::mpsc, thread};

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn idle(runtime: &TaskRuntime) {
        assert!(runtime.wait_until_idle(TIMEOUT).unwrap());
    }

    #[cfg(feature = "tracy")]
    #[test]
    #[ignore = "requires local Tracy tools and an isolated TRACY_PORT"]
    fn continuous_permit_wait_has_one_zone() -> anyhow::Result<()> {
        use std::{env, net::TcpListener, path::PathBuf, process::Command, time::Instant};
        use tracy_client::Client;

        let tools = PathBuf::from(env::var("OPENHOOD_TEST_TRACY_TOOLS")?);
        let command = |tool: &str| {
            let mut command =
                Command::new(tools.join(format!("{tool}{}", env::consts::EXE_SUFFIX)));
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000);
            }
            command
        };
        let port = env::var("TRACY_PORT")?.parse::<u16>()?;
        anyhow::ensure!(port != 0 && port != 8086, "use an isolated Tracy port");
        drop(TcpListener::bind(("127.0.0.1", port))?);
        let temp = tempfile::tempdir()?;
        let trace = temp.path().join("permits.tracy");
        let runtime = TaskRuntime::new(0);
        let sleeper = |id| {
            let worker = runtime.register_worker(id, FirstPermit::Waiting).unwrap();
            let (started, ready) = mpsc::channel();
            let handle = thread::spawn(move || {
                let state = worker.shared.lock().unwrap();
                started.send(()).unwrap();
                worker.shared.wait_for_permit(id, state).unwrap()
            });
            ready.recv_timeout(TIMEOUT).unwrap();
            // Acquiring the lock proves the worker reached its first condvar wait.
            drop(runtime.shared.lock().unwrap());
            handle
        };
        let before_connection = sleeper(1);
        let _client = Client::start();
        let mut collector = command("tracy-capture")
            .args(["-a", "127.0.0.1", "-p", &port.to_string(), "-s", "2", "-o"])
            .arg(&trace)
            .spawn()?;
        let deadline = Instant::now() + TIMEOUT;
        while !Client::is_connected() {
            if collector.try_wait()?.is_some() || Instant::now() > deadline {
                let _ = collector.kill();
                let _ = collector.wait();
                anyhow::bail!("collector did not connect");
            }
            thread::sleep(Duration::from_millis(5));
        }
        let after_connection = sleeper(2);
        for _ in 0..16 {
            // Dispatch and completion notify both sleepers. The immediate grant never waits.
            let immediate = runtime.register(3)?;
            assert_eq!(runtime.dispatch(0)?, Some(3));
            immediate.wait_for_start()?.unwrap().finish()?;
            thread::sleep(Duration::from_millis(2));
        }
        assert!(runtime.cancel(2)?);
        assert!(!after_connection.join().unwrap());
        assert!(runtime.wake(1)?);
        assert_eq!(runtime.dispatch(0)?, Some(1));
        assert!(before_connection.join().unwrap());
        assert!(collector.wait()?.success());
        let csv = command("tracy-csvexport")
            .args(["--unwrap", "--sep", "|"])
            .arg(trace)
            .output()?;
        assert!(csv.status.success());
        let csv = String::from_utf8(csv.stdout)?;
        let workers: Vec<_> = csv
            .lines()
            .filter(|line| line.starts_with("oh-scripthost::worker_permit_wait|"))
            .map(|line| line.split('|').nth(5).unwrap())
            .collect();
        assert_eq!(workers.len(), 2);
        assert_ne!(workers[0], workers[1]);
        Ok(())
    }

    #[test]
    fn created_workers_wait_for_their_simulator_phase() {
        use crate::scheduler::Execution::{OneShot, Task, Threaded};
        let runtime = TaskRuntime::new(40);
        let created = |id, mode| {
            runtime
                .register_worker(id, FirstPermit::Created(mode))
                .unwrap()
        };
        let threaded = created(17, Threaded);
        let task = created(12, Task);
        let once = created(14, OneShot);
        let sleeper = runtime.register_worker(9, FirstPermit::Waiting).unwrap();
        assert!(runtime.resume_after(9, 1).unwrap());
        assert!(!runtime.wake(17).unwrap());
        assert!(!runtime.resume_after(14, 0).unwrap());
        assert_eq!(runtime.dispatch(40).unwrap(), None);
        runtime.begin_pass().unwrap();
        runtime.publish_created(|_| Some(vec![14, 17, 12])).unwrap();
        assert_eq!(runtime.dispatch(40).unwrap(), Some(12));
        task.wait_for_start().unwrap().unwrap().finish().unwrap();
        assert_eq!(runtime.dispatch(40).unwrap(), None);
        let first = runtime.dispatch_simulator(81, |_| Some(vec![14, 17]), |tick| tick == 41);
        assert_eq!(first.unwrap(), Some(14));
        once.wait_for_start().unwrap().unwrap().finish().unwrap();
        assert_eq!(runtime.dispatch(81).unwrap(), Some(17));
        threaded
            .wait_for_start()
            .unwrap()
            .unwrap()
            .finish()
            .unwrap();
        assert_eq!(runtime.dispatch(81).unwrap(), Some(9));
        sleeper.wait_for_start().unwrap().unwrap().finish().unwrap();
        assert_eq!(runtime.dispatch(81).unwrap(), None);
        assert_eq!(runtime.now().unwrap(), 81);
    }

    #[test]
    fn creation_during_a_tick_keeps_task_mode_for_the_next_pass() {
        let runtime = TaskRuntime::new(8);
        let parent = runtime.register(1).unwrap();
        assert_eq!(runtime.dispatch(8).unwrap(), Some(1));
        let active = parent.wait_for_start().unwrap().unwrap();
        let worker = runtime
            .register_worker(2, FirstPermit::Created(crate::scheduler::Execution::Task))
            .unwrap();
        assert_eq!(
            runtime.dispatch_simulator(18, |_| panic!("still running"), |_| true),
            Err(ScheduleError::TaskRunning(1).into())
        );
        active.finish().unwrap();
        assert_eq!(
            runtime
                .dispatch_simulator(8, |_| panic!("same tick"), |_| true)
                .unwrap(),
            None
        );
        assert_eq!(
            runtime
                .dispatch_simulator(
                    18,
                    |created| {
                        assert!(!created[&2].published);
                        Some(vec![2])
                    },
                    |_| true
                )
                .unwrap(),
            None
        );
        assert_eq!(runtime.now().unwrap(), 18);
        assert!(!runtime.wake(2).unwrap());
        runtime.begin_pass().unwrap();
        runtime
            .publish_created(|created| {
                assert!(created[&2].published);
                Some(vec![2])
            })
            .unwrap();
        assert_eq!(runtime.dispatch(18).unwrap(), Some(2));
        worker.wait_for_start().unwrap().unwrap().finish().unwrap();
    }

    #[test]
    fn external_work_controls_its_own_wake_and_respects_cancellation() {
        for cancel in [false, true] {
            let runtime = TaskRuntime::new(0);
            let worker = runtime.register(9).unwrap();
            let (release, rendering) = mpsc::channel();
            let thread = thread::spawn(move || {
                let mut task = worker.wait_for_start().unwrap().unwrap();
                let frame = task
                    .external(|| rendering.recv_timeout(TIMEOUT).unwrap())
                    .unwrap();
                if frame.is_some() {
                    task.finish().unwrap();
                }
                frame
            });
            assert_eq!(runtime.dispatch(0).unwrap(), Some(9));
            idle(&runtime);
            assert!(!runtime.wake(9).unwrap());
            assert!(!runtime.resume_after(9, 0).unwrap());
            assert_eq!(runtime.dispatch(50).unwrap(), None);
            if cancel {
                assert!(runtime.cancel(9).unwrap());
            }
            release.send(7).unwrap();
            if !cancel {
                let start = std::time::Instant::now();
                while runtime.dispatch(50).unwrap().is_none() {
                    assert!(start.elapsed() < TIMEOUT);
                    thread::yield_now();
                }
            }
            assert_eq!(thread.join().unwrap(), (!cancel).then_some(7));
        }
    }

    #[test]
    fn dispatches_and_resumes_workers_in_deadline_order() {
        let runtime = TaskRuntime::new(0);
        let (events, received) = mpsc::channel();
        let workers: Vec<_> = [9, 2]
            .into_iter()
            .map(|id| {
                let worker = runtime.register(id).unwrap();
                let events = events.clone();
                thread::spawn(move || {
                    let mut task = worker.wait_for_start().unwrap().unwrap();
                    events.send((id, "start")).unwrap();
                    sleep_with_local_state(&mut task, 3);
                    events.send((id, "resume")).unwrap();
                    task.finish().unwrap();
                })
            })
            .collect();

        for id in [9, 2] {
            assert_eq!(runtime.dispatch(0).unwrap(), Some(id));
            assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), (id, "start"));
            idle(&runtime);
        }
        assert_eq!(runtime.now().unwrap(), 0);
        assert!(received.try_recv().is_err());
        assert_eq!(runtime.dispatch(2).unwrap(), None);
        assert!(received.try_recv().is_err());
        for id in [9, 2] {
            assert_eq!(runtime.dispatch(20).unwrap(), Some(id));
            assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), (id, "resume"));
            idle(&runtime);
            assert_eq!(runtime.now().unwrap(), 3);
        }
        assert_eq!(runtime.dispatch(20).unwrap(), None);
        assert_eq!(runtime.now().unwrap(), 20);
        for worker in workers {
            worker.join().unwrap();
        }
    }

    fn sleep_with_local_state(task: &mut RunningTask, local: u64) {
        assert!(task.sleep(local).unwrap());
        assert_eq!(local, 3);
    }

    #[test]
    fn resumes_the_parked_worker_at_its_restored_deadline() {
        let runtime = TaskRuntime::new(4);
        let worker = runtime.register(17).unwrap();
        let (events, received) = mpsc::channel();
        let worker_runtime = runtime.clone();
        let handle = thread::spawn(move || {
            let mut task = worker.wait_for_start().unwrap().unwrap();
            let thread_before_wait = thread::current().id();
            let local = String::from("saved frame state");
            events
                .send((thread_before_wait, task.id(), 0, None))
                .unwrap();
            assert!(task.wait().unwrap());
            events
                .send((
                    thread::current().id(),
                    task.id(),
                    worker_runtime.now().unwrap(),
                    Some(local),
                ))
                .unwrap();
            task.finish().unwrap();
        });

        assert_eq!(runtime.dispatch(4).unwrap(), Some(17));
        let (thread_before_wait, id, _, _) = received.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(id, 17);
        idle(&runtime);

        assert_eq!(runtime.dispatch(10).unwrap(), None);
        assert!(runtime.resume_after(17, 99).unwrap());
        assert!(!runtime.resume_after(17, 0).unwrap());
        assert!(received.try_recv().is_err());
        assert_eq!(runtime.dispatch(108).unwrap(), None);
        assert!(received.try_recv().is_err());

        assert_eq!(runtime.dispatch(120).unwrap(), Some(17));
        assert_eq!(
            received.recv_timeout(TIMEOUT).unwrap(),
            (
                thread_before_wait,
                id,
                109,
                Some(String::from("saved frame state"))
            )
        );
        idle(&runtime);
        handle.join().unwrap();
        assert_eq!(runtime.dispatch(120).unwrap(), None);
    }

    #[test]
    fn publishes_deadlines_before_start_and_resume_and_rejects_failed_updates() {
        let runtime = TaskRuntime::new(7);
        let worker = runtime.register(19).unwrap();
        let published = Arc::new(AtomicU64::new(0));
        let observed = Arc::clone(&published);
        let (events, received) = mpsc::channel();
        let handle = thread::spawn(move || {
            let mut task = worker.wait_for_start().unwrap().unwrap();
            events.send(observed.load(Ordering::Acquire)).unwrap();
            assert!(task.sleep(5).unwrap());
            events.send(observed.load(Ordering::Acquire)).unwrap();
            task.finish().unwrap();
        });
        let publish = |tick| {
            published.store(tick, Ordering::Release);
            true
        };

        assert_eq!(
            runtime.dispatch_with_tick(40, |_| false),
            Err(ScheduleError::TickPublicationRejected(7).into())
        );
        assert_eq!(runtime.now().unwrap(), 7);
        assert!(runtime.wait_until_idle(Duration::ZERO).unwrap());
        assert!(received.try_recv().is_err());

        assert_eq!(runtime.dispatch_with_tick(40, publish).unwrap(), Some(19));
        assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), 7);
        idle(&runtime);
        assert_eq!(
            runtime.dispatch_with_tick(40, |_| false),
            Err(ScheduleError::TickPublicationRejected(12).into())
        );
        assert_eq!(runtime.now().unwrap(), 7);
        assert!(runtime.wait_until_idle(Duration::ZERO).unwrap());

        assert_eq!(runtime.dispatch_with_tick(40, publish).unwrap(), Some(19));
        assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), 12);
        idle(&runtime);
        assert_eq!(
            runtime.dispatch_with_tick(40, |_| false),
            Err(ScheduleError::TickPublicationRejected(40).into())
        );
        assert_eq!(runtime.now().unwrap(), 12);
        assert_eq!(runtime.dispatch_with_tick(40, publish).unwrap(), None);
        assert_eq!(published.load(Ordering::Acquire), 40);
        assert_eq!(runtime.now().unwrap(), 40);
        handle.join().unwrap();
    }

    #[test]
    fn worker_yields_until_the_next_pass_and_can_be_cancelled_while_deferred() {
        let runtime = TaskRuntime::new(4);
        let worker = runtime.register(7).unwrap();
        let (events, received) = mpsc::channel();
        let handle = thread::spawn(move || {
            let mut task = worker.wait_for_start().unwrap().unwrap();
            assert!(task.yield_until_next_pass().unwrap());
            events.send("resumed").unwrap();
            assert!(!task.yield_until_next_pass().unwrap());
            events.send("cancelled").unwrap();
        });

        assert_eq!(runtime.dispatch(4).unwrap(), Some(7));
        idle(&runtime);
        assert_eq!(runtime.dispatch(4).unwrap(), None);
        assert!(received.try_recv().is_err());
        runtime.begin_pass().unwrap();
        assert_eq!(runtime.dispatch(4).unwrap(), Some(7));
        assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), "resumed");
        idle(&runtime);
        assert_eq!(runtime.now().unwrap(), 4);
        assert!(runtime.cancel(7).unwrap());
        assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), "cancelled");
        handle.join().unwrap();
        runtime.begin_pass().unwrap();
        assert_eq!(runtime.dispatch(4).unwrap(), None);
    }

    #[test]
    fn cancellation_releases_the_waiter_before_the_id_can_be_reused() {
        let runtime = TaskRuntime::new(4);
        let worker = runtime.register(7).unwrap();
        let (events, received) = mpsc::channel();
        let (steps, step) = mpsc::channel();
        let handle = thread::spawn(move || {
            let mut task = worker.wait_for_start().unwrap().unwrap();
            events.send("running").unwrap();
            step.recv_timeout(TIMEOUT).unwrap();
            assert!(task.wait().unwrap());
            events.send("woken").unwrap();
            assert!(!task.wait().unwrap());
            events.send("cancelled").unwrap();
            step.recv_timeout(TIMEOUT).unwrap();
        });
        assert_eq!(runtime.dispatch(4).unwrap(), Some(7));
        assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), "running");
        assert!(!runtime.wait_until_idle(Duration::ZERO).unwrap());
        steps.send(()).unwrap();
        idle(&runtime);
        assert_eq!(runtime.now().unwrap(), 4);
        assert!(runtime.wake(7).unwrap());
        assert!(received.try_recv().is_err());
        assert_eq!(runtime.dispatch(4).unwrap(), Some(7));
        assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), "woken");
        idle(&runtime);
        assert!(runtime.cancel(7).unwrap());
        assert_eq!(received.recv_timeout(TIMEOUT).unwrap(), "cancelled");
        assert!(matches!(
            runtime.register(7),
            Err(TaskRuntimeError::Scheduler(ScheduleError::DuplicateTask(7)))
        ));
        steps.send(()).unwrap();
        handle.join().unwrap();
        drop(runtime.register(7).unwrap());
        assert_eq!(runtime.dispatch(4).unwrap(), None);
    }
}
