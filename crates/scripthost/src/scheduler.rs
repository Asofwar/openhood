//! Deterministic scheduling on an externally driven simulation clock.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

/// A nonzero task identifier chosen by the caller.
pub type TaskId = u64;

/// An invalid scheduler command or exhausted counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleError {
    ZeroId,
    DuplicateTask(TaskId),
    TaskRunning(TaskId),
    TaskNotRunning(TaskId),
    TimeReversed { now: u64, through: u64 },
    TickPublicationRejected(u64),
    ObjectPublicationRejected,
    DeadlineOverflow,
    SequenceExhausted,
}

impl fmt::Display for ScheduleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::ZeroId => formatter.write_str("task ID must be nonzero"),
            Self::DuplicateTask(id) => write!(formatter, "task {id} already exists"),
            Self::TaskRunning(id) => write!(formatter, "task {id} is still running"),
            Self::TaskNotRunning(id) => write!(formatter, "task {id} is not running"),
            Self::TimeReversed { now, through } => {
                write!(
                    formatter,
                    "scheduler cannot advance from tick {now} to {through}"
                )
            }
            Self::TickPublicationRejected(tick) => {
                write!(formatter, "clock rejected scheduler tick {tick}")
            }
            Self::ObjectPublicationRejected => {
                formatter.write_str("simulator did not publish the registered objects")
            }
            Self::DeadlineOverflow => formatter.write_str("sleep deadline exceeds the clock range"),
            Self::SequenceExhausted => formatter.write_str("scheduler enqueue sequence exhausted"),
        }
    }
}

impl Error for ScheduleError {}

#[derive(Debug, Clone, Copy, PartialOrd, Ord, PartialEq, Eq)]
enum Queue {
    Created,
    Scheduled,
}

type QueueKey = (u64, Queue, u64, TaskId);

/// Execution tables used for the first call on a newly created script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Execution {
    OneShot,
    Threaded,
    Task,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Pass,
    Tick,
}

impl Execution {
    fn phase(self) -> Phase {
        match self {
            Self::OneShot | Self::Threaded => Phase::Tick,
            Self::Task => Phase::Pass,
        }
    }
}

/// A worker waiting for its first permit or retained for later Task passes.
#[derive(Debug, Clone, Copy)]
pub struct CreatedWorker {
    pub execution: Execution,
    /// The simulator has already moved the object out of its pending table.
    pub published: bool,
    /// Standalone ITask objects enter the pending table in registration order.
    pub standalone_order: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
enum Pending {
    Ready(QueueKey),
    Sleeping(QueueKey),
    Waiting,
    External,
    Deferred(u64),
}

/// A worker's suspension state at the scheduler's current tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suspension {
    /// Ready for dispatch or deferred to the next pass.
    Ready,
    /// The delay remaining until the scheduled permit.
    Sleeping(u64),
    /// Parked until another task wakes it.
    Waiting,
    /// A native operation has released the permit.
    External,
}

/// How a task enters the native simulation phases.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FirstPermit {
    /// Ordinary simulation work waits in the ready queue.
    Queued,
    /// A standalone ITask first runs on the next pass, even at a frozen tick.
    NextPass,
    /// A saved worker waits for its restored deadline.
    Waiting,
    /// The loader grants one PostLoad call at the current tick.
    Initialization,
    /// Creation reserves the worker before the simulator publishes the object.
    Created(Execution),
}

/// Orders tasks by simulation deadline, execution phase and enqueue order.
///
/// The caller dispatches one task at a time and reports its next transition.
/// The scheduler owns no worker threads and does not read the wall clock.
#[derive(Debug)]
pub struct Scheduler {
    now: u64,
    next_sequence: u64,
    running: Option<TaskId>,
    deadlines: BTreeSet<QueueKey>,
    deferred: BTreeSet<(u64, TaskId)>,
    pending: BTreeMap<TaskId, Pending>,
    created: BTreeMap<TaskId, CreatedWorker>,
}

impl Scheduler {
    /// Creates an empty scheduler at an absolute simulation tick.
    pub fn new(now: u64) -> Self {
        Self {
            now,
            next_sequence: 0,
            running: None,
            deadlines: BTreeSet::new(),
            deferred: BTreeSet::new(),
            pending: BTreeMap::new(),
            created: BTreeMap::new(),
        }
    }

    /// Returns the current absolute simulation tick.
    pub fn now(&self) -> u64 {
        self.now
    }

    /// Inspect a suspended task without reordering or dispatching its permit.
    pub fn suspension(&self, id: TaskId) -> Option<Suspension> {
        match self.pending.get(&id) {
            Some(Pending::Sleeping((until, ..))) => {
                Some(Suspension::Sleeping(until.saturating_sub(self.now)))
            }
            Some(Pending::Waiting) => Some(Suspension::Waiting),
            Some(Pending::External) => Some(Suspension::External),
            Some(Pending::Ready(_) | Pending::Deferred(_)) => Some(Suspension::Ready),
            None if self.running != Some(id) && self.created.contains_key(&id) => {
                Some(Suspension::Ready)
            }
            None => None,
        }
    }

    /// Returns the task currently permitted to execute, if any.
    pub fn running(&self) -> Option<TaskId> {
        self.running
    }

    /// Queues a new task at the current tick.
    pub fn enqueue(&mut self, id: TaskId) -> Result<(), ScheduleError> {
        self.register(id, FirstPermit::Queued)
    }

    /// Registers the first permit in its designated execution phase.
    pub(crate) fn register(
        &mut self,
        id: TaskId,
        permit: FirstPermit,
    ) -> Result<(), ScheduleError> {
        if id == 0 {
            return Err(ScheduleError::ZeroId);
        }
        if self.running == Some(id)
            || self.pending.contains_key(&id)
            || self.created.contains_key(&id)
        {
            return Err(ScheduleError::DuplicateTask(id));
        }
        let initial = match permit {
            FirstPermit::Created(_) | FirstPermit::NextPass => {
                let (execution, standalone_order) = match permit {
                    FirstPermit::Created(execution) => (execution, None),
                    _ => (Execution::Task, Some(self.take_sequence()?)),
                };
                self.created.insert(
                    id,
                    CreatedWorker {
                        execution,
                        published: false,
                        standalone_order,
                    },
                );
                return Ok(());
            }
            FirstPermit::Initialization => {
                if let Some(running) = self.running {
                    return Err(ScheduleError::TaskRunning(running));
                }
                self.running = Some(id);
                return Ok(());
            }
            FirstPermit::Waiting => Pending::Waiting,
            FirstPermit::Queued => Pending::Ready(self.next_key(self.now, id)?),
        };
        self.insert_pending(id, initial);
        Ok(())
    }

    /// Readmits workers deferred by the previous pass at the current tick.
    ///
    /// Deferred workers retain their yield sequence relative to other workers
    /// ready at that tick. Starting a pass does not dispatch or advance time.
    pub fn begin_pass(&mut self) -> Result<(), ScheduleError> {
        if let Some(id) = self.running {
            return Err(ScheduleError::TaskRunning(id));
        }
        for (sequence, id) in std::mem::take(&mut self.deferred) {
            self.insert_pending(
                id,
                Pending::Ready((self.now, Queue::Scheduled, sequence, id)),
            );
        }
        Ok(())
    }

    /// Run the simulator's publication step only when crossing a tick boundary.
    pub(crate) fn crosses_tick(&self, through: u64) -> bool {
        through > self.now && !self.deadlines.first().is_some_and(|key| key.0 <= self.now)
    }

    /// A pass starts Task objects. A positive tick starts OneShot, then Threaded,
    /// before waking suspended scripts at that tick.
    pub(crate) fn publish_created(
        &mut self,
        phase: Phase,
        publish: impl FnOnce(&BTreeMap<TaskId, CreatedWorker>) -> Option<Vec<TaskId>>,
    ) -> Result<(), ScheduleError> {
        if let Some(id) = self.running {
            return Err(ScheduleError::TaskRunning(id));
        }
        let deadline = self
            .now
            .checked_add(u64::from(phase == Phase::Tick))
            .ok_or(ScheduleError::DeadlineOverflow)?;
        let due = self
            .created
            .iter()
            .filter(|(id, worker)| {
                worker.execution.phase() == phase && !self.pending.contains_key(id)
            })
            .count();
        self.next_sequence
            .checked_add(due as u64)
            .ok_or(ScheduleError::SequenceExhausted)?;
        let order = publish(&self.created).ok_or(ScheduleError::ObjectPublicationRejected)?;
        if order.len() != self.created.len()
            || !order
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
                .iter()
                .eq(self.created.keys())
        {
            return Err(ScheduleError::ObjectPublicationRejected);
        }
        for id in order {
            let worker = self.created.get_mut(&id).unwrap();
            worker.published = true;
            if worker.execution.phase() != phase || self.pending.contains_key(&id) {
                continue;
            }
            if worker.standalone_order.is_none() {
                self.created.remove(&id);
            }
            let key = (deadline, Queue::Created, self.next_sequence, id);
            self.next_sequence += 1;
            self.insert_pending(id, Pending::Ready(key));
        }
        Ok(())
    }

    /// Dispatches at most one due task through the inclusive horizon.
    ///
    /// A dispatched task observes its own deadline. With no due task, the clock
    /// advances to the horizon. Keep calling until no task is returned.
    pub fn dispatch(&mut self, through: u64) -> Result<Option<TaskId>, ScheduleError> {
        self.dispatch_with_tick(through, |_| true)
    }

    pub(crate) fn dispatch_with_tick(
        &mut self,
        through: u64,
        publish_tick: impl FnOnce(u64) -> bool,
    ) -> Result<Option<TaskId>, ScheduleError> {
        if let Some(id) = self.running {
            return Err(ScheduleError::TaskRunning(id));
        }
        if through < self.now {
            return Err(ScheduleError::TimeReversed {
                now: self.now,
                through,
            });
        }
        let due = self
            .deadlines
            .first()
            .copied()
            .filter(|key| key.0 <= through);
        let tick = due.map_or(through, |key| key.0);
        if !publish_tick(tick) {
            return Err(ScheduleError::TickPublicationRejected(tick));
        }
        self.now = tick;
        let Some(key) = due else {
            return Ok(None);
        };
        let (_, _, _, id) = key;
        self.deadlines.remove(&key);
        self.pending.remove(&id);
        self.running = Some(id);
        Ok(Some(id))
    }

    /// Suspends the running task for a number of simulation ticks.
    /// A zero delay yields to other tasks already queued for the current tick.
    pub fn sleep(&mut self, id: TaskId, delay: u64) -> Result<(), ScheduleError> {
        self.check_running(id)?;
        let pending = self.pending_after(id, delay)?;
        self.running = None;
        self.insert_pending(id, pending);
        Ok(())
    }

    /// Releases the current permit until the driver starts another pass.
    pub fn yield_until_next_pass(&mut self, id: TaskId) -> Result<(), ScheduleError> {
        self.check_running(id)?;
        // The Task table will revisit this worker in bucket order. A second
        // entry in the ordinary deferred queue would grant two permits.
        if self.created.contains_key(&id) {
            self.running = None;
            return Ok(());
        }
        let (_, _, sequence, _) = self.next_key(self.now, id)?;
        self.running = None;
        self.insert_pending(id, Pending::Deferred(sequence));
        Ok(())
    }

    /// Suspends the running task until an explicit wake.
    pub fn wait(&mut self, id: TaskId) -> Result<(), ScheduleError> {
        self.check_running(id)?;
        self.running = None;
        self.insert_pending(id, Pending::Waiting);
        Ok(())
    }

    pub(crate) fn wait_for_external(&mut self, id: TaskId) -> Result<(), ScheduleError> {
        self.check_running(id)?;
        self.running = None;
        self.insert_pending(id, Pending::External);
        Ok(())
    }

    pub(crate) fn complete_external(&mut self, id: TaskId) -> Result<bool, ScheduleError> {
        if !matches!(self.pending.get(&id), Some(Pending::External)) {
            return Ok(false);
        }
        let key = self.next_key(self.now, id)?;
        self.insert_pending(id, Pending::Ready(key));
        Ok(true)
    }

    /// Queues a sleeping or waiting task at the current tick.
    /// Returns false for absent, ready, running or deferred tasks.
    pub fn wake(&mut self, id: TaskId) -> Result<bool, ScheduleError> {
        if !matches!(
            self.pending.get(&id),
            Some(Pending::Sleeping(_) | Pending::Waiting)
        ) {
            return Ok(false);
        }
        let key = self.next_key(self.now, id)?;
        self.remove_pending(id);
        self.insert_pending(id, Pending::Ready(key));
        Ok(true)
    }

    /// Schedules an indefinitely waiting task after its remaining simulation ticks.
    ///
    /// Returns false if the task is no longer waiting for an explicit wake.
    /// A zero delay queues the task at the current tick.
    pub fn resume_after(
        &mut self,
        id: TaskId,
        remaining_ticks: u64,
    ) -> Result<bool, ScheduleError> {
        if !matches!(self.pending.get(&id), Some(Pending::Waiting)) {
            return Ok(false);
        }
        let pending = self.pending_after(id, remaining_ticks)?;
        self.insert_pending(id, pending);
        Ok(true)
    }

    /// Completes the running task and releases its ID.
    pub fn finish(&mut self, id: TaskId) -> Result<(), ScheduleError> {
        self.check_running(id)?;
        self.running = None;
        self.created.remove(&id);
        Ok(())
    }

    /// Removes a pending task. A running task must report a transition first.
    /// Returns whether a task was removed.
    pub fn cancel(&mut self, id: TaskId) -> Result<bool, ScheduleError> {
        if self.running == Some(id) {
            return Err(ScheduleError::TaskRunning(id));
        }
        let registered = self.created.remove(&id).is_some();
        Ok(self.remove_pending(id) || registered)
    }

    fn check_running(&self, id: TaskId) -> Result<(), ScheduleError> {
        if self.running == Some(id) {
            Ok(())
        } else {
            Err(ScheduleError::TaskNotRunning(id))
        }
    }

    fn pending_after(&mut self, id: TaskId, delay: u64) -> Result<Pending, ScheduleError> {
        let deadline = self
            .now
            .checked_add(delay)
            .ok_or(ScheduleError::DeadlineOverflow)?;
        let key = self.next_key(deadline, id)?;
        Ok(if delay == 0 {
            Pending::Ready(key)
        } else {
            Pending::Sleeping(key)
        })
    }

    fn next_key(&mut self, deadline: u64, id: TaskId) -> Result<QueueKey, ScheduleError> {
        Ok((deadline, Queue::Scheduled, self.take_sequence()?, id))
    }

    fn take_sequence(&mut self) -> Result<u64, ScheduleError> {
        let sequence = self.next_sequence;
        self.next_sequence = sequence
            .checked_add(1)
            .ok_or(ScheduleError::SequenceExhausted)?;
        Ok(sequence)
    }

    fn insert_pending(&mut self, id: TaskId, pending: Pending) {
        match pending {
            Pending::Ready(key) | Pending::Sleeping(key) => {
                self.deadlines.insert(key);
            }
            Pending::Deferred(sequence) => {
                self.deferred.insert((sequence, id));
            }
            Pending::Waiting | Pending::External => {}
        }
        self.pending.insert(id, pending);
    }

    fn remove_pending(&mut self, id: TaskId) -> bool {
        let Some(pending) = self.pending.remove(&id) else {
            return false;
        };
        match pending {
            Pending::Ready(key) | Pending::Sleeping(key) => {
                self.deadlines.remove(&key);
            }
            Pending::Deferred(sequence) => {
                self.deferred.remove(&(sequence, id));
            }
            Pending::Waiting | Pending::External => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{ScheduleError, Scheduler, Suspension, TaskId};

    #[test]
    fn initialization_grants_only_its_own_task_without_advancing_time() {
        use super::FirstPermit;
        let mut scheduler = Scheduler::new(31);
        scheduler.enqueue(4).unwrap();
        scheduler.register(7, FirstPermit::Initialization).unwrap();
        assert_eq!(scheduler.running(), Some(7));
        assert_eq!(scheduler.now(), 31);
        assert_eq!(
            scheduler.register(8, FirstPermit::Initialization),
            Err(ScheduleError::TaskRunning(7))
        );
        scheduler.sleep(7, 0).unwrap();
        assert_eq!(scheduler.cancel(7), Ok(true));
        scheduler.register(7, FirstPermit::Initialization).unwrap();
        scheduler.finish(7).unwrap();
        assert_eq!(scheduler.cancel(7), Ok(false));
        assert_eq!(scheduler.dispatch(31), Ok(Some(4)));
    }

    #[test]
    fn reports_the_remaining_delay_without_rescheduling() {
        let mut scheduler = Scheduler::new(5);
        scheduler.enqueue(17).unwrap();
        assert_eq!(scheduler.suspension(17), Some(Suspension::Ready));
        assert_eq!(scheduler.dispatch(5).unwrap(), Some(17));
        assert_eq!(scheduler.suspension(17), None);
        scheduler.sleep(17, 10).unwrap();
        assert_eq!(scheduler.dispatch(9).unwrap(), None);
        assert_eq!(scheduler.suspension(17), Some(Suspension::Sleeping(6)));
        assert!(scheduler.wake(17).unwrap());
        assert_eq!(scheduler.dispatch(9).unwrap(), Some(17));
        scheduler.wait(17).unwrap();
        assert_eq!(scheduler.suspension(17), Some(Suspension::Waiting));
        scheduler.cancel(17).unwrap();
        assert_eq!(scheduler.suspension(17), None);
    }

    #[test]
    fn processes_deadlines_in_order_and_yields_zero_delay_at_the_tail() {
        let mut scheduler = Scheduler::new(10);
        scheduler.enqueue(80).unwrap();
        scheduler.enqueue(7).unwrap();
        scheduler.enqueue(12).unwrap();

        assert_eq!(scheduler.dispatch(35), Ok(Some(80)));
        scheduler.sleep(80, 0).unwrap();
        assert_eq!(scheduler.dispatch(35), Ok(Some(7)));
        scheduler.sleep(7, 9).unwrap();
        assert_eq!(scheduler.dispatch(35), Ok(Some(12)));
        scheduler.sleep(12, 4).unwrap();
        assert_eq!(scheduler.dispatch(35), Ok(Some(80)));
        assert_eq!(scheduler.now(), 10);
        scheduler.finish(80).unwrap();
        assert_eq!(scheduler.dispatch(35), Ok(Some(12)));
        assert_eq!(scheduler.now(), 14);
        scheduler.finish(12).unwrap();
        assert_eq!(scheduler.dispatch(35), Ok(Some(7)));
        assert_eq!(scheduler.now(), 19);
        scheduler.finish(7).unwrap();
        assert_eq!(scheduler.dispatch(35), Ok(None));
        assert_eq!(scheduler.now(), 35);
    }

    #[test]
    fn paused_time_leaves_sleepers_pending_and_wake_replaces_original_deadline() {
        let mut scheduler = Scheduler::new(0);
        scheduler.enqueue(5).unwrap();
        scheduler.enqueue(1).unwrap();
        assert_eq!(scheduler.dispatch(0), Ok(Some(5)));
        scheduler.sleep(5, 20).unwrap();
        assert_eq!(scheduler.dispatch(0), Ok(Some(1)));
        scheduler.wait(1).unwrap();
        assert_eq!(scheduler.dispatch(0), Ok(None));
        assert_eq!(scheduler.dispatch(0), Ok(None));
        assert_eq!(scheduler.now(), 0);

        assert_eq!(scheduler.wake(1), Ok(true));
        assert_eq!(scheduler.wake(5), Ok(true));
        assert_eq!(scheduler.wake(5), Ok(false));
        assert_eq!(scheduler.dispatch(0), Ok(Some(1)));
        scheduler.finish(1).unwrap();
        assert_eq!(scheduler.dispatch(0), Ok(Some(5)));
        scheduler.finish(5).unwrap();
        assert_eq!(scheduler.dispatch(20), Ok(None));
    }

    #[test]
    fn next_pass_readmits_yielded_tasks_in_sequence_at_the_current_tick() {
        let mut scheduler = Scheduler::new(10);
        for id in [90, 3, 7] {
            scheduler.enqueue(id).unwrap();
            assert_eq!(scheduler.dispatch(10), Ok(Some(id)));
            assert_eq!(scheduler.begin_pass(), Err(ScheduleError::TaskRunning(id)));
            scheduler.yield_until_next_pass(id).unwrap();
        }
        assert_eq!(scheduler.wake(90), Ok(false));
        assert_eq!(scheduler.enqueue(90), Err(ScheduleError::DuplicateTask(90)));
        assert_eq!(scheduler.cancel(3), Ok(true));
        assert_eq!(scheduler.dispatch(10), Ok(None));
        assert_eq!(scheduler.dispatch(12), Ok(None));
        scheduler.enqueue(3).unwrap();

        scheduler.begin_pass().unwrap();
        assert_eq!(scheduler.now(), 12);
        for id in [90, 7, 3] {
            assert_eq!(scheduler.dispatch(12), Ok(Some(id)));
            scheduler.finish(id).unwrap();
            assert_eq!(scheduler.now(), 12);
        }
        assert_eq!(scheduler.dispatch(12), Ok(None));
    }

    #[test]
    fn equivalent_horizons_keep_ties_and_periodic_runs_in_order() {
        fn trace(horizons: impl IntoIterator<Item = u64>) -> Vec<(u64, TaskId)> {
            let mut scheduler = Scheduler::new(0);
            scheduler.enqueue(9).unwrap();
            scheduler.enqueue(2).unwrap();
            let mut observed = Vec::new();
            for through in horizons {
                while let Some(id) = scheduler.dispatch(through).unwrap() {
                    observed.push((scheduler.now(), id));
                    scheduler.sleep(id, 3).unwrap();
                }
            }
            observed
        }

        let expected = vec![(0, 9), (0, 2), (3, 9), (3, 2), (6, 9), (6, 2)];
        assert_eq!(trace([0, 0, 1, 2, 3, 4, 5, 6]), expected);
        assert_eq!(trace([6]), expected);
    }

    #[test]
    fn cancel_removes_ready_sleeping_and_waiting_tasks() {
        let mut scheduler = Scheduler::new(0);
        scheduler.enqueue(1).unwrap();
        scheduler.enqueue(2).unwrap();
        scheduler.enqueue(3).unwrap();
        assert_eq!(scheduler.dispatch(0), Ok(Some(1)));
        assert_eq!(scheduler.cancel(1), Err(ScheduleError::TaskRunning(1)));
        scheduler.sleep(1, 5).unwrap();
        assert_eq!(scheduler.dispatch(0), Ok(Some(2)));
        scheduler.wait(2).unwrap();
        assert_eq!(scheduler.cancel(1), Ok(true));
        assert_eq!(scheduler.cancel(2), Ok(true));
        assert_eq!(scheduler.cancel(3), Ok(true));
        assert_eq!(scheduler.wake(2), Ok(false));
        assert_eq!(scheduler.cancel(3), Ok(false));
        assert_eq!(scheduler.dispatch(5), Ok(None));
    }

    #[test]
    fn reschedules_only_indefinite_waiters_and_preserves_them_on_overflow() {
        let mut scheduler = Scheduler::new(u64::MAX - 2);

        assert_eq!(scheduler.resume_after(2, 0), Ok(false));
        scheduler.enqueue(1).unwrap();
        scheduler.enqueue(2).unwrap();
        assert_eq!(scheduler.resume_after(2, 0), Ok(false));

        assert_eq!(scheduler.dispatch(u64::MAX), Ok(Some(1)));
        assert_eq!(scheduler.resume_after(1, 0), Ok(false));
        scheduler.sleep(1, 2).unwrap();
        assert_eq!(scheduler.resume_after(1, 0), Ok(false));

        assert_eq!(scheduler.dispatch(u64::MAX), Ok(Some(2)));
        scheduler.wait(2).unwrap();
        assert_eq!(
            scheduler.resume_after(2, 3),
            Err(ScheduleError::DeadlineOverflow)
        );
        assert_eq!(scheduler.dispatch(u64::MAX - 1), Ok(None));
        assert_eq!(scheduler.resume_after(2, 0), Ok(true));
        assert_eq!(scheduler.resume_after(2, 1), Ok(false));
        assert_eq!(scheduler.dispatch(u64::MAX), Ok(Some(2)));
        assert_eq!(scheduler.now(), u64::MAX - 1);
        scheduler.finish(2).unwrap();

        assert_eq!(scheduler.dispatch(u64::MAX), Ok(Some(1)));
        assert_eq!(scheduler.now(), u64::MAX);
    }

    #[test]
    fn restored_waiters_remain_wakeable_and_cancellable() {
        let mut scheduler = Scheduler::new(0);
        for id in [1, 2, 3] {
            scheduler.enqueue(id).unwrap();
            assert_eq!(scheduler.dispatch(0), Ok(Some(id)));
            if id == 3 {
                scheduler.yield_until_next_pass(id).unwrap();
            } else {
                scheduler.wait(id).unwrap();
            }
        }

        assert_eq!(scheduler.resume_after(3, 1), Ok(false));
        assert_eq!(scheduler.resume_after(1, 5), Ok(true));
        assert_eq!(scheduler.resume_after(2, 5), Ok(true));
        assert_eq!(scheduler.wake(1), Ok(true));
        assert_eq!(scheduler.cancel(2), Ok(true));
        assert_eq!(scheduler.dispatch(5), Ok(Some(1)));
        assert_eq!(scheduler.now(), 0);
        scheduler.finish(1).unwrap();
        assert_eq!(scheduler.dispatch(5), Ok(None));
        scheduler.begin_pass().unwrap();
        assert_eq!(scheduler.dispatch(5), Ok(Some(3)));
    }

    #[test]
    fn invalid_commands_leave_time_and_running_task_intact() {
        let mut scheduler = Scheduler::new(u64::MAX - 1);
        assert_eq!(scheduler.enqueue(0), Err(ScheduleError::ZeroId));
        scheduler.enqueue(9).unwrap();
        assert_eq!(scheduler.enqueue(9), Err(ScheduleError::DuplicateTask(9)));
        assert_eq!(
            scheduler.dispatch(u64::MAX - 2),
            Err(ScheduleError::TimeReversed {
                now: u64::MAX - 1,
                through: u64::MAX - 2,
            })
        );
        assert_eq!(scheduler.dispatch(u64::MAX), Ok(Some(9)));
        assert_eq!(
            scheduler.dispatch(u64::MAX),
            Err(ScheduleError::TaskRunning(9))
        );
        assert_eq!(scheduler.sleep(9, 2), Err(ScheduleError::DeadlineOverflow));
        assert_eq!(scheduler.wait(3), Err(ScheduleError::TaskNotRunning(3)));
        assert_eq!(scheduler.finish(3), Err(ScheduleError::TaskNotRunning(3)));
        assert_eq!(scheduler.running(), Some(9));
        assert_eq!(scheduler.now(), u64::MAX - 1);
        scheduler.sleep(9, 1).unwrap();
        assert_eq!(scheduler.dispatch(u64::MAX), Ok(Some(9)));
    }

    #[test]
    fn pass_tasks_keep_one_permit_and_respect_an_explicit_simulation_sleep() {
        use super::{FirstPermit, Phase};
        let mut scheduler = Scheduler::new(1);
        scheduler.register(5, FirstPermit::NextPass).unwrap();
        let publish = |s: &mut Scheduler, phase| {
            s.publish_created(phase, |workers| Some(workers.keys().copied().collect()))
                .unwrap();
        };
        publish(&mut scheduler, Phase::Tick);
        assert_eq!(scheduler.dispatch(2), Ok(None));
        publish(&mut scheduler, Phase::Pass);
        assert_eq!(scheduler.dispatch(2), Ok(Some(5)));
        scheduler.sleep(5, 3).unwrap();
        publish(&mut scheduler, Phase::Pass);
        assert_eq!(scheduler.dispatch(4), Ok(None));
        assert_eq!(scheduler.dispatch(5), Ok(Some(5)));
        scheduler.yield_until_next_pass(5).unwrap();
        publish(&mut scheduler, Phase::Pass);
        publish(&mut scheduler, Phase::Pass);
        assert_eq!(scheduler.cancel(5), Ok(true));
        assert_eq!(scheduler.dispatch(5), Ok(None));
        assert_eq!(scheduler.cancel(5), Ok(false));
    }

    #[test]
    fn created_workers_are_admitted_as_a_complete_batch_before_a_future_deadline() {
        use super::{Execution, FirstPermit, Phase};
        let mut scheduler = Scheduler::new(19);
        for id in [1, 2] {
            scheduler
                .register(id, FirstPermit::Created(Execution::Threaded))
                .unwrap();
        }
        for invalid in [vec![1], vec![2, 2], vec![1, 3]] {
            assert_eq!(
                scheduler.publish_created(Phase::Tick, |_| Some(invalid)),
                Err(ScheduleError::ObjectPublicationRejected)
            );
            assert!(scheduler.deadlines.is_empty());
        }
        scheduler.next_sequence = u64::MAX - 1;
        assert_eq!(
            scheduler.publish_created(Phase::Tick, |_| panic!("must not consume PendingAdds")),
            Err(ScheduleError::SequenceExhausted)
        );
        scheduler.next_sequence = 0;
        scheduler
            .publish_created(Phase::Tick, |_| Some(vec![2, 1]))
            .unwrap();
        assert_eq!(
            scheduler.dispatch_with_tick(80, |_| false),
            Err(ScheduleError::TickPublicationRejected(20))
        );
        assert_eq!(scheduler.now(), 19);
        assert_eq!(scheduler.dispatch(80), Ok(Some(2)));
        scheduler.finish(2).unwrap();
        assert_eq!(scheduler.dispatch(80), Ok(Some(1)));
        assert_eq!(scheduler.now(), 20);
    }

    #[test]
    fn exhausted_sequence_keeps_a_sleeping_task_at_its_original_deadline() {
        let mut scheduler = Scheduler::new(0);
        scheduler.enqueue(1).unwrap();
        assert_eq!(scheduler.dispatch(0), Ok(Some(1)));
        scheduler.sleep(1, 9).unwrap();
        scheduler.next_sequence = u64::MAX;
        assert_eq!(scheduler.wake(1), Err(ScheduleError::SequenceExhausted));
        assert_eq!(scheduler.dispatch(8), Ok(None));
        assert_eq!(scheduler.dispatch(9), Ok(Some(1)));
        assert_eq!(scheduler.sleep(1, 0), Err(ScheduleError::SequenceExhausted));
        assert_eq!(scheduler.running(), Some(1));
    }
}
