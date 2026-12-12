//! Bounded event capture and elapsed-time accounting for the embedded Mono profiler.

use anyhow::{anyhow, bail, ensure, Result};
use crossbeam_queue::ArrayQueue;
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::ffi::ManagedProfileBridge;

/// Default queue size: room for the bursts of a saved world load.
const EVENT_CAPACITY: usize = 1 << 22;
/// Largest accepted `OPENHOOD_PROFILE_EVENT_CAPACITY`.
const MAX_EVENT_CAPACITY: usize = 1 << 26;
const GC_EVENT_CAPACITY: usize = 1 << 16;
static NEXT_THREAD: AtomicUsize = AtomicUsize::new(1);

thread_local! {
    static THREAD_EVENT: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static ROOT_FRAMES: RefCell<RootFrames> = const { RefCell::new(RootFrames(Vec::new())) };
}

pub(crate) struct Profiler {
    started: Instant,
    recording: AtomicBool,
    in_flight: AtomicUsize,
    events: ArrayQueue<Event>,
    dropped: AtomicUsize,
    next_gc_slot: AtomicUsize,
    gc_slots: Box<[OnceLock<GcEvent>]>,
    worker: Mutex<Worker>,
    methods: Mutex<BTreeMap<usize, MethodName>>,
    bridge: OnceLock<ManagedProfileBridge>,
}

enum Worker {
    Idle,
    Running(JoinHandle<Replay>),
    Finished,
}

struct InFlight<'a>(&'a AtomicUsize);

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy)]
enum EventKind {
    Enter(usize),
    Leave(usize),
    Allocation(u32),
}

#[repr(u8)]
#[derive(Debug, PartialEq, Eq)]
enum RootMarker {
    End = 0,
    Begin = 1,
    Invalidate = 2,
}

struct RootFrames(Vec<usize>);

impl RootFrames {
    fn record(&mut self, kind: EventKind) -> Option<RootMarker> {
        match kind {
            EventKind::Enter(method) => {
                self.0.push(method);
                (self.0.len() == 1).then_some(RootMarker::Begin)
            }
            EventKind::Leave(method) => {
                let active = self.0.pop()?;
                if active != method {
                    self.0.clear();
                    Some(RootMarker::Invalidate)
                } else {
                    self.0.is_empty().then_some(RootMarker::End)
                }
            }
            EventKind::Allocation(_) => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Event {
    elapsed_ns: u64,
    thread: usize,
    sequence: usize,
    kind: EventKind,
}

#[derive(Clone, Copy)]
struct GcEvent {
    elapsed_ns: u64,
    generation: u32,
    starting: bool,
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct MethodName {
    assembly: String,
    class: String,
    signature: String,
    method_token: u32,
}

#[derive(Default, Serialize)]
struct AllocationStats {
    count: u64,
    bytes: u64,
}

impl AllocationStats {
    fn record(&mut self, bytes: u32) {
        self.count += 1;
        self.bytes += u64::from(bytes);
    }

    fn merge(&mut self, other: &Self) {
        self.count += other.count;
        self.bytes += other.bytes;
    }
}

#[derive(Default, Serialize)]
struct MethodStats {
    entered_calls: u64,
    completed_calls: u64,
    inclusive_elapsed_ns: u64,
    exclusive_elapsed_ns: u64,
    allocations: AllocationStats,
}

impl MethodStats {
    fn merge(&mut self, other: &Self) {
        self.entered_calls += other.entered_calls;
        self.completed_calls += other.completed_calls;
        self.inclusive_elapsed_ns += other.inclusive_elapsed_ns;
        self.exclusive_elapsed_ns += other.exclusive_elapsed_ns;
        self.allocations.merge(&other.allocations);
    }
}

#[derive(Serialize)]
struct MethodRow {
    #[serde(flatten)]
    name: MethodName,
    #[serde(flatten)]
    stats: MethodStats,
}

#[derive(Serialize)]
struct ClassRow {
    assembly: String,
    class: String,
    #[serde(flatten)]
    stats: MethodStats,
}

#[derive(Default, Serialize)]
struct GcStats {
    completed_pauses: u64,
    total_pause_ns: u64,
    max_pause_ns: u64,
}

#[derive(Default, Serialize)]
struct CaptureStatus {
    event_capacity: usize,
    gc_event_capacity: usize,
    replayed_events: usize,
    discarded_events_after_capacity: usize,
    discarded_gc_events_after_capacity: usize,
    reserved_events_outside_published_prefix: usize,
    thread_event_gaps: usize,
    unmatched_method_exits: usize,
    invalidated_method_frames: usize,
    open_method_frames: usize,
    unmatched_gc_ends: usize,
    repeated_gc_starts: usize,
    open_gc_pauses: usize,
    methods_without_metadata: usize,
}

#[derive(Serialize)]
pub(crate) struct ProfileReport {
    capture: CaptureStatus,
    methods: Vec<MethodRow>,
    classes: Vec<ClassRow>,
    allocations: AllocationStats,
    unattributed_allocations: AllocationStats,
    gc_by_generation: BTreeMap<u32, GcStats>,
}

#[derive(Default)]
struct Replay {
    threads: HashMap<usize, ThreadEvents>,
    methods: HashMap<usize, MethodStats>,
    gc_start: Option<u64>,
    gc_stats: BTreeMap<u32, GcStats>,
    allocations: AllocationStats,
    unattributed: AllocationStats,
    capture: CaptureStatus,
}

#[derive(Default)]
struct ThreadEvents {
    next_sequence: usize,
    stack: Vec<Frame>,
}

struct Frame {
    method: usize,
    entered_ns: u64,
    child_ns: u64,
}

/// Queue size from `OPENHOOD_PROFILE_EVENT_CAPACITY`, or the default.
fn event_capacity(value: Option<&str>) -> usize {
    value
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|capacity| (1..=MAX_EVENT_CAPACITY).contains(capacity))
        .unwrap_or(EVENT_CAPACITY)
}

impl Profiler {
    pub(crate) fn new() -> Self {
        Self::with_capacity(event_capacity(
            std::env::var("OPENHOOD_PROFILE_EVENT_CAPACITY")
                .ok()
                .as_deref(),
        ))
    }

    fn with_capacity(capacity: usize) -> Self {
        Self {
            started: Instant::now(),
            recording: AtomicBool::new(false),
            in_flight: AtomicUsize::new(0),
            events: ArrayQueue::new(capacity),
            dropped: AtomicUsize::new(0),
            next_gc_slot: AtomicUsize::new(0),
            gc_slots: std::iter::repeat_with(OnceLock::new)
                .take(GC_EVENT_CAPACITY)
                .collect(),
            worker: Mutex::new(Worker::Idle),
            methods: Mutex::new(BTreeMap::new()),
            bridge: OnceLock::new(),
        }
    }

    pub(crate) fn attach_bridge(&self, path: &Path) -> Result<()> {
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        ensure!(
            matches!(*worker, Worker::Idle),
            "attach the managed profiling bridge before starting capture"
        );
        ensure!(
            self.bridge.get().is_none(),
            "managed profiling bridge already attached"
        );
        self.bridge
            .set(ManagedProfileBridge::load(path)?)
            .map_err(|_| anyhow!("managed profiling bridge already attached"))
    }

    pub(crate) fn start_recording(self: &Arc<Self>) -> std::io::Result<bool> {
        let mut worker = self
            .worker
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if !matches!(*worker, Worker::Idle) {
            return Ok(false);
        }
        self.recording.store(true, Ordering::SeqCst);
        let profiler = Arc::clone(self);
        let result = thread::Builder::new()
            .name("mono-profiler".to_owned())
            .spawn(move || profiler.collect());
        match result {
            Ok(handle) => {
                *worker = Worker::Running(handle);
                Ok(true)
            }
            Err(error) => {
                self.recording.store(false, Ordering::SeqCst);
                *worker = Worker::Finished;
                Err(error)
            }
        }
    }

    pub(crate) fn is_recording(&self) -> bool {
        self.recording.load(Ordering::Acquire)
    }

    // Called by the JIT notification outside the timed event callbacks.
    pub(crate) fn register_method(
        &self,
        method: usize,
        method_token: u32,
        assembly: &str,
        class: &str,
        signature: &str,
    ) {
        self.methods
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .entry(method)
            .or_insert_with(|| MethodName {
                assembly: assembly.to_owned(),
                class: class.to_owned(),
                signature: signature.to_owned(),
                method_token,
            });
    }

    pub(crate) fn method_enter(&self, method: usize) {
        self.record_method(EventKind::Enter(method));
    }

    pub(crate) fn method_leave(&self, method: usize) {
        self.record_method(EventKind::Leave(method));
    }

    pub(crate) fn allocation(&self, bytes: u32) {
        let Some(_event) = self.begin_event() else {
            return;
        };
        self.enqueue(EventKind::Allocation(bytes));
    }

    pub(crate) fn gc_pause(&self, starting: bool, generation: u32) {
        let Some(_event) = self.begin_event() else {
            return;
        };
        let index = self.next_gc_slot.fetch_add(1, Ordering::Relaxed);
        if let Some(slot) = self.gc_slots.get(index) {
            // The world is stopped. Publish in an independent single-writer slot.
            let _ = slot.set(GcEvent {
                elapsed_ns: self.elapsed_ns(),
                generation,
                starting,
            });
        }
    }

    fn begin_event(&self) -> Option<InFlight<'_>> {
        if !self.is_recording() {
            return None;
        }
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        let guard = InFlight(&self.in_flight);
        // Recheck after incrementing so the drain cannot miss a late producer.
        self.recording.load(Ordering::SeqCst).then_some(guard)
    }

    fn elapsed_ns(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    fn record_method(&self, kind: EventKind) {
        let Some(_event) = self.begin_event() else {
            return;
        };
        self.enqueue(kind);
        if let Some(bridge) = self.bridge.get() {
            let marker = ROOT_FRAMES
                .try_with(|frames| frames.borrow_mut().record(kind))
                .ok()
                .flatten();
            if let Some(marker) = marker {
                bridge.mark(marker as u8);
            }
        }
    }

    fn enqueue(&self, kind: EventKind) {
        let (thread, sequence) = thread_event();
        let event = Event {
            elapsed_ns: self.elapsed_ns(),
            thread,
            sequence,
            kind,
        };
        if self.events.push(event).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn collect(&self) -> Replay {
        let mut replay = Replay::default();
        loop {
            while let Some(event) = self.events.pop() {
                replay.record(event);
            }
            if !self.recording.load(Ordering::SeqCst) && self.in_flight.load(Ordering::SeqCst) == 0
            {
                // A publisher could have completed after the last empty read.
                while let Some(event) = self.events.pop() {
                    replay.record(event);
                }
                return replay;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    pub(crate) fn finish(&self) -> Result<ProfileReport> {
        let handle = {
            let mut worker = self
                .worker
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            match std::mem::replace(&mut *worker, Worker::Finished) {
                Worker::Running(handle) => {
                    self.recording.store(false, Ordering::SeqCst);
                    handle
                }
                idle_or_finished => {
                    *worker = idle_or_finished;
                    bail!("Mono profiler is not recording");
                }
            }
        };
        let mut replay = handle
            .join()
            .map_err(|_| anyhow!("Mono profiler background worker panicked"))?;
        replay.capture.event_capacity = self.events.capacity();
        replay.capture.discarded_events_after_capacity = self.dropped.load(Ordering::Relaxed);
        self.collect_gc(&mut replay);
        let names = self
            .methods
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        Ok(replay.report(&names))
    }

    fn collect_gc(&self, replay: &mut Replay) {
        let recorded = self.next_gc_slot.load(Ordering::Relaxed);
        let reserved = recorded.min(self.gc_slots.len());
        replay.capture.gc_event_capacity = self.gc_slots.len();
        replay.capture.discarded_gc_events_after_capacity = recorded - reserved;
        for (index, slot) in self.gc_slots[..reserved].iter().enumerate() {
            let Some(event) = slot.get() else {
                replay.capture.reserved_events_outside_published_prefix = reserved - index;
                break;
            };
            replay.record_gc(*event);
        }
    }
}

fn thread_event() -> (usize, usize) {
    THREAD_EVENT.with(|slot| {
        let (mut thread, sequence) = slot.get();
        if thread == 0 {
            thread = NEXT_THREAD.fetch_add(1, Ordering::Relaxed);
        }
        slot.set((thread, sequence.wrapping_add(1)));
        (thread, sequence)
    })
}

impl Replay {
    fn record(&mut self, event: Event) {
        self.capture.replayed_events += 1;
        let thread = self
            .threads
            .entry(event.thread)
            .or_insert_with(|| ThreadEvents {
                next_sequence: event.sequence,
                ..ThreadEvents::default()
            });
        let stack = &mut thread.stack;
        if event.sequence != thread.next_sequence {
            self.capture.thread_event_gaps += 1;
            self.capture.invalidated_method_frames += stack.len();
            stack.clear();
        }
        thread.next_sequence = event.sequence.wrapping_add(1);
        match event.kind {
            EventKind::Enter(method) => {
                self.methods.entry(method).or_default().entered_calls += 1;
                stack.push(Frame {
                    method,
                    entered_ns: event.elapsed_ns,
                    child_ns: 0,
                });
            }
            EventKind::Leave(method) => Self::leave(
                stack,
                &mut self.methods,
                &mut self.capture,
                method,
                event.elapsed_ns,
            ),
            EventKind::Allocation(bytes) => {
                self.allocations.record(bytes);
                if let Some(frame) = stack.last() {
                    self.methods
                        .entry(frame.method)
                        .or_default()
                        .allocations
                        .record(bytes);
                } else {
                    self.unattributed.record(bytes);
                }
            }
        }
    }

    fn record_gc(&mut self, event: GcEvent) {
        self.capture.replayed_events += 1;
        if event.starting {
            if self.gc_start.replace(event.elapsed_ns).is_some() {
                self.capture.repeated_gc_starts += 1;
            }
        } else if let Some(start) = self.gc_start.take() {
            let elapsed = event.elapsed_ns.saturating_sub(start);
            // SGen can report a different generation at restart than at stop.
            let stats = self.gc_stats.entry(event.generation).or_default();
            stats.completed_pauses += 1;
            stats.total_pause_ns += elapsed;
            stats.max_pause_ns = stats.max_pause_ns.max(elapsed);
        } else {
            self.capture.unmatched_gc_ends += 1;
        }
    }

    fn leave(
        stack: &mut Vec<Frame>,
        methods: &mut HashMap<usize, MethodStats>,
        capture: &mut CaptureStatus,
        method: usize,
        elapsed_ns: u64,
    ) {
        let Some(frame) = stack.pop() else {
            capture.unmatched_method_exits += 1;
            return;
        };
        if frame.method != method {
            capture.unmatched_method_exits += 1;
            capture.invalidated_method_frames += 1 + stack.len();
            stack.clear();
            return;
        }

        let elapsed = elapsed_ns.saturating_sub(frame.entered_ns);
        let stats = methods.entry(method).or_default();
        stats.completed_calls += 1;
        stats.inclusive_elapsed_ns += elapsed;
        stats.exclusive_elapsed_ns += elapsed.saturating_sub(frame.child_ns);
        if let Some(parent) = stack.last_mut() {
            parent.child_ns += elapsed;
        }
    }

    fn report(mut self, names: &BTreeMap<usize, MethodName>) -> ProfileReport {
        self.capture.open_method_frames =
            self.threads.values().map(|thread| thread.stack.len()).sum();
        self.capture.open_gc_pauses = usize::from(self.gc_start.is_some());
        let mut named_methods = BTreeMap::<_, MethodStats>::new();
        for (method, stats) in self.methods {
            let Some(name) = names.get(&method) else {
                self.capture.methods_without_metadata += 1;
                continue;
            };
            named_methods.entry(name).or_default().merge(&stats);
        }
        let mut methods = Vec::with_capacity(named_methods.len());
        let mut classes = BTreeMap::<_, MethodStats>::new();
        for (name, stats) in named_methods {
            classes
                .entry((&name.assembly, &name.class))
                .or_default()
                .merge(&stats);
            methods.push(MethodRow {
                name: name.clone(),
                stats,
            });
        }
        methods.sort_by(|first, second| {
            second
                .stats
                .inclusive_elapsed_ns
                .cmp(&first.stats.inclusive_elapsed_ns)
                .then_with(|| first.name.assembly.cmp(&second.name.assembly))
                .then_with(|| first.name.class.cmp(&second.name.class))
                .then_with(|| first.name.signature.cmp(&second.name.signature))
                .then_with(|| first.name.method_token.cmp(&second.name.method_token))
        });
        let classes = classes
            .into_iter()
            .map(|((assembly, class), stats)| ClassRow {
                assembly: assembly.clone(),
                class: class.clone(),
                stats,
            })
            .collect();
        ProfileReport {
            capture: self.capture,
            methods,
            classes,
            allocations: self.allocations,
            unattributed_allocations: self.unattributed,
            gc_by_generation: self.gc_stats,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_markers_ignore_nested_recursive_frames_and_leading_unmatched_exits() {
        use EventKind::{Enter, Leave};
        let mut frames = RootFrames(Vec::new());
        assert_eq!(frames.record(Leave(4)), None);
        assert_eq!(frames.record(Enter(4)), Some(RootMarker::Begin));
        assert_eq!(frames.record(Enter(4)), None);
        assert_eq!(frames.record(Enter(7)), None);
        assert_eq!(frames.record(Leave(7)), None);
        assert_eq!(frames.record(Leave(4)), None);
        assert_eq!(frames.record(Leave(4)), Some(RootMarker::End));
    }

    #[test]
    fn mismatched_leave_invalidates_the_root_and_allows_fresh_markers() {
        use EventKind::{Enter, Leave};
        let mut frames = RootFrames(Vec::new());
        assert_eq!(frames.record(Enter(4)), Some(RootMarker::Begin));
        assert_eq!(frames.record(Enter(7)), None);
        assert_eq!(frames.record(Leave(4)), Some(RootMarker::Invalidate));
        assert_eq!(frames.record(Leave(7)), None);
        assert_eq!(frames.record(Enter(3)), Some(RootMarker::Begin));
        assert_eq!(frames.record(Leave(3)), Some(RootMarker::End));
    }

    #[test]
    fn pairs_gc_pauses_when_sgen_changes_the_collection_generation() {
        let mut replay = Replay::default();
        for (elapsed_ns, generation, starting) in
            [(3, 0, true), (16, 1, false), (20, 1, true), (24, 0, false)]
        {
            replay.record_gc(GcEvent {
                elapsed_ns,
                generation,
                starting,
            });
        }
        let profile = replay.report(&BTreeMap::new());
        assert_eq!(profile.gc_by_generation[&1].completed_pauses, 1);
        assert_eq!(profile.gc_by_generation[&1].total_pause_ns, 13);
        assert_eq!(profile.gc_by_generation[&0].completed_pauses, 1);
        assert_eq!(profile.gc_by_generation[&0].total_pause_ns, 4);
        assert_eq!(profile.capture.repeated_gc_starts, 0);
        assert_eq!(profile.capture.unmatched_gc_ends, 0);
        assert_eq!(profile.capture.open_gc_pauses, 0);
    }

    #[test]
    fn event_capacity_is_configurable_within_bounds() {
        assert_eq!(event_capacity(None), EVENT_CAPACITY);
        assert_eq!(event_capacity(Some("4096")), 4096);
        for rejected in ["0", "-1", "x", "", "67108865"] {
            assert_eq!(event_capacity(Some(rejected)), EVENT_CAPACITY, "{rejected}");
        }
        assert_eq!(event_capacity(Some("67108864")), MAX_EVENT_CAPACITY);
    }

    #[test]
    fn replays_nested_and_recursive_calls_with_thread_local_allocation_attribution() {
        use EventKind::*;
        let mut replay = Replay::default();
        for (elapsed_ns, thread, sequence, kind) in [
            (0, 1, 0, Enter(1)),
            (5, 1, 1, Enter(2)),
            (6, 2, 0, Allocation(60)),
            (8, 1, 2, Enter(2)),
            (9, 1, 3, Allocation(100)),
            (11, 1, 4, Leave(2)),
            (20, 1, 5, Leave(2)),
            (23, 1, 6, Allocation(200)),
            (25, 1, 7, Leave(1)),
            (27, 1, 8, Enter(2)),
        ] {
            replay.record(Event {
                elapsed_ns,
                thread,
                sequence,
                kind,
            });
        }
        replay.record_gc(GcEvent {
            elapsed_ns: 13,
            generation: 1,
            starting: true,
        });
        replay.record_gc(GcEvent {
            elapsed_ns: 17,
            generation: 1,
            starting: false,
        });
        let profiler = Profiler::with_capacity(1);
        profiler.register_method(1, 0x0600_0001, "Fixture", "Work", "Outer()");
        profiler.register_method(2, 0x0600_0002, "Fixture", "Work", "Inner()");
        let report = replay.report(&profiler.methods.into_inner().unwrap());
        assert_eq!(report.capture.open_method_frames, 1);
        assert_eq!(report.capture.unmatched_method_exits, 0);

        let outer = &report.methods[0];
        assert_eq!(outer.name.signature, "Outer()");
        assert_eq!(outer.stats.inclusive_elapsed_ns, 25);
        assert_eq!(outer.stats.exclusive_elapsed_ns, 10);
        assert_eq!(outer.stats.allocations.bytes, 200);

        let inner = &report.methods[1];
        assert_eq!(inner.stats.entered_calls, 3);
        assert_eq!(inner.stats.completed_calls, 2);
        assert_eq!(inner.stats.inclusive_elapsed_ns, 18);
        assert_eq!(inner.stats.exclusive_elapsed_ns, 15);
        assert_eq!(inner.stats.allocations.bytes, 100);

        assert_eq!(report.classes[0].stats.inclusive_elapsed_ns, 43);
        assert_eq!(report.classes[0].stats.exclusive_elapsed_ns, 25);
        assert_eq!(report.allocations.count, 3);
        assert_eq!(report.allocations.bytes, 360);
        assert_eq!(report.unattributed_allocations.bytes, 60);
        assert_eq!(report.gc_by_generation[&1].total_pause_ns, 4);
    }

    #[test]
    fn reports_capacity_loss_and_excludes_unfinished_time() {
        let profiler = Arc::new(Profiler::with_capacity(2));
        profiler.register_method(1, 0x0600_0001, "Fixture", "Work", "Main()");
        profiler.allocation(75);
        profiler.recording.store(true, Ordering::SeqCst);
        profiler.method_enter(1);
        profiler.allocation(25);
        profiler.method_leave(1);
        profiler.gc_pause(true, 1);
        profiler.gc_pause(false, 1);

        assert!(profiler.start_recording().unwrap());
        assert!(!profiler.start_recording().unwrap());
        let report = profiler.finish().unwrap();
        assert!(profiler.finish().is_err());
        assert!(!profiler.start_recording().unwrap());
        assert_eq!(report.capture.replayed_events, 4);
        assert_eq!(report.capture.discarded_events_after_capacity, 1);
        assert_eq!(report.capture.open_method_frames, 1);
        assert_eq!(report.methods[0].stats.completed_calls, 0);
        assert_eq!(report.methods[0].stats.inclusive_elapsed_ns, 0);
        assert_eq!(report.methods[0].stats.allocations.bytes, 25);
        assert_eq!(report.gc_by_generation[&1].completed_pauses, 1);
    }

    #[test]
    fn separates_distinct_method_definitions_with_the_same_display_name() {
        let profiler = Arc::new(Profiler::with_capacity(4));
        assert!(profiler.finish().is_err());
        profiler.register_method(1, 0x0600_0001, "Fixture", "Work", "Convert(Work)");
        profiler.register_method(2, 0x0600_0002, "Fixture", "Work", "Convert(Work)");
        assert!(profiler.start_recording().unwrap());
        profiler.method_enter(1);
        profiler.method_leave(1);
        profiler.method_enter(2);
        profiler.method_leave(2);
        let report = profiler.finish().unwrap();
        assert_eq!(report.methods.len(), 2);
        assert_ne!(
            report.methods[0].name.method_token,
            report.methods[1].name.method_token
        );
    }

    #[test]
    fn invalidates_recursive_frames_when_the_queue_loses_an_event() {
        let mut replay = Replay::default();
        for (elapsed_ns, sequence, kind) in [
            (0, 0, EventKind::Enter(1)),
            (5, 2, EventKind::Leave(1)),
            (8, 3, EventKind::Enter(1)),
            (10, 4, EventKind::Leave(1)),
        ] {
            replay.record(Event {
                elapsed_ns,
                thread: 1,
                sequence,
                kind,
            });
        }

        assert_eq!(replay.capture.thread_event_gaps, 1);
        assert_eq!(replay.capture.invalidated_method_frames, 1);
        assert_eq!(replay.capture.unmatched_method_exits, 1);
        assert_eq!(replay.methods[&1].completed_calls, 1);
        assert_eq!(replay.methods[&1].inclusive_elapsed_ns, 2);
    }
}
