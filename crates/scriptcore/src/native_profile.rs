//! Wall-clock profile of the generated native entry points.
//!
//! `OPENHOOD_NATIVE_PROFILE=<path>` turns it on. Every generated stub holds a
//! [`Call`] guard for the duration of its body. The profile keeps, per entry
//! point, the call count and the inclusive, self and maximum time. Self time
//! excludes nested generated calls on the same thread; time spent in managed
//! callbacks entered from a native body stays in that body's self time.
//! Time a task worker spends suspended in the scheduler ([`blocked`]), for
//! example in `Simulator_SleepImpl`, is excluded from every open call on that
//! thread: the worker is waiting, not running native code.
//!
//! The live window reports each frame's simulation step through
//! [`oh_native_profile_frame_v1`]. The frame's native time is the sum of the
//! outermost generated calls finished since the previous frame, on any thread.
//! The frame also counts the script calls that kept their frame for a save.
//! The rest of the step is Mono, managed scripts and scheduler waits.
//!
//! Output: `<path>` is the ranked table, rewritten every [`REPORT_EVERY`]
//! frames and on [`oh_native_profile_flush_v1`]. `<path>.frames.csv` holds one
//! line per frame, buffered and flushed with each table, so a crash loses up
//! to `REPORT_EVERY - 1` lines. Without the variable a stub pays one atomic load.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

/// Frames between two rewrites of the ranked table.
pub(crate) const REPORT_EVERY: u64 = 600;

static PROFILE: OnceLock<Option<Profile>> = OnceLock::new();

thread_local! {
    /// One accumulator per open generated call on this thread.
    static NESTED: RefCell<Vec<Open>> = const { RefCell::new(Vec::new()) };
    /// Total time of [`working`] sections on this thread.
    static WORKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The route search stage running on this thread, since when, and the
    /// stage times not yet handed to the profile.
    static STAGES: RefCell<Stages> = const {
        RefCell::new(Stages {
            current: None,
            done: Vec::new(),
        })
    };
}

struct Stages {
    current: Option<(&'static str, Instant)>,
    done: Vec<Entry>,
}

impl Stages {
    fn close(&mut self, now: Instant) {
        let Some((name, since)) = self.current.take() else {
            return;
        };
        let ns = saturating_ns(now.duration_since(since));
        let index = match self.done.iter().position(|entry| entry.function == name) {
            Some(index) => index,
            None => {
                self.done.push(Entry {
                    class: "stage",
                    function: name,
                    ..Entry::default()
                });
                self.done.len() - 1
            }
        };
        let entry = &mut self.done[index];
        entry.calls += 1;
        entry.total_ns = entry.total_ns.saturating_add(ns);
        entry.self_ns = entry.total_ns;
        entry.max_ns = entry.max_ns.max(ns);
    }
}

/// `OPENHOOD_NATIVE_PROFILE_STAGES=1` adds route search stages to the
/// profile. They cost a clock read per stage change, so they are separate.
fn stages_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        PROFILE.get_or_init(Profile::from_env).is_some()
            && std::env::var_os("OPENHOOD_NATIVE_PROFILE_STAGES").is_some_and(|v| v == "1")
    })
}

/// Time inside an open call that is not its own.
#[derive(Clone, Copy, Default)]
struct Open {
    /// Measured time of nested generated calls.
    nested: u64,
    /// Time suspended in the scheduler, including nested calls' suspensions.
    blocked: u64,
}

/// Accumulated time of one generated function.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) class: &'static str,
    pub(crate) function: &'static str,
    pub(crate) calls: u64,
    pub(crate) total_ns: u64,
    pub(crate) self_ns: u64,
    pub(crate) max_ns: u64,
}

#[derive(Clone, Default)]
struct Frames {
    count: u64,
    simulation_us: u64,
    native_ns: u64,
    native_calls: u64,
    captured_calls: u64,
}

struct State {
    /// Indexed by the generated function number.
    entries: Vec<Entry>,
    /// Wall time of route search stages, see [`stage`].
    stages: HashMap<&'static str, Entry>,
    frames: Frames,
    frame_log: Option<BufWriter<File>>,
}

struct Profile {
    report: PathBuf,
    /// Serializes table writes, which run outside `state`.
    writing: Mutex<()>,
    /// Outermost native time and calls since the last frame.
    outer_ns: AtomicU64,
    outer_calls: AtomicU64,
    state: Mutex<State>,
}

/// Times one generated native call until dropped.
pub(crate) struct Call {
    profile: &'static Profile,
    slot: u32,
    class: &'static str,
    function: &'static str,
    start: Instant,
}

/// Starts timing a generated stub. `None` when the profile is off.
#[inline]
pub(crate) fn enter(slot: u32, class: &'static str, function: &'static str) -> Option<Call> {
    let profile = PROFILE.get_or_init(Profile::from_env).as_ref()?;
    // A thread being torn down still runs the call, untimed.
    NESTED
        .try_with(|nested| nested.borrow_mut().push(Open::default()))
        .ok()?;
    Some(Call {
        profile,
        slot,
        class,
        function,
        start: Instant::now(),
    })
}

impl Drop for Call {
    fn drop(&mut self) {
        let wall = saturating_ns(self.start.elapsed());
        let (open, outermost) = NESTED
            .try_with(|nested| {
                let mut nested = nested.borrow_mut();
                let open = nested.pop().unwrap_or_default();
                let elapsed = wall.saturating_sub(open.blocked);
                let outermost = match nested.last_mut() {
                    Some(parent) => {
                        parent.nested = parent.nested.saturating_add(elapsed);
                        parent.blocked = parent.blocked.saturating_add(open.blocked);
                        false
                    }
                    None => true,
                };
                (open, outermost)
            })
            .unwrap_or((Open::default(), true));
        let elapsed = wall.saturating_sub(open.blocked);
        let inner = open.nested;
        if outermost {
            self.profile.outer_ns.fetch_add(elapsed, Ordering::Relaxed);
            self.profile.outer_calls.fetch_add(1, Ordering::Relaxed);
        }
        let mut state = self.profile.lock();
        let slot = self.slot as usize;
        if state.entries.len() <= slot {
            state.entries.resize(slot + 1, Entry::default());
        }
        let entry = &mut state.entries[slot];
        entry.class = self.class;
        entry.function = self.function;
        entry.calls += 1;
        entry.total_ns = entry.total_ns.saturating_add(elapsed);
        entry.self_ns = entry.self_ns.saturating_add(elapsed.saturating_sub(inner));
        entry.max_ns = entry.max_ns.max(elapsed);
        drop(state);
        // A stage marked outside a route search, as by a slot or point
        // query, ends with the native call instead of the next search.
        #[cfg(native_stubs)]
        self.profile.close_stages();
    }
}

/// Starts route search stage `name` on this thread and ends the previous
/// one. The time between two stage marks goes to the earlier stage, so the
/// stages of one search add up to its wall time. The last stage ends with
/// the search or with the generated call that marked it. Nothing happens
/// while the profile is off.
#[inline]
pub(crate) fn stage(name: &'static str) {
    if !stages_on() {
        return;
    }
    let _ = STAGES.try_with(|stages| {
        let mut stages = stages.borrow_mut();
        if stages
            .current
            .is_some_and(|(current, _)| std::ptr::eq(current, name))
        {
            return;
        }
        let now = Instant::now();
        stages.close(now);
        stages.current = Some((name, now));
    });
}

/// Counts one event, such as a cache hit, as a stage without time.
#[cfg(native_stubs)]
pub(crate) fn tally(name: &'static str) {
    if !stages_on() {
        return;
    }
    let _ = STAGES.try_with(|stages| {
        let mut stages = stages.borrow_mut();
        let now = Instant::now();
        let running = stages.current.take();
        stages.current = Some((name, now));
        stages.close(now);
        stages.current = running;
    });
}

/// Counts one event as [`tally`] does, named `<what> <file>:<line>` after
/// a source location.
#[cfg(native_stubs)]
pub(crate) fn tally_at(what: &'static str, at: &'static std::panic::Location<'static>) {
    type Names = HashMap<(&'static str, &'static str, u32), &'static str>;
    static NAMES: Mutex<Option<Names>> = Mutex::new(None);
    if !stages_on() {
        return;
    }
    let name = {
        let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
        let names = names.get_or_insert_with(HashMap::new);
        // One leaked name per counted source line.
        *names
            .entry((what, at.file(), at.line()))
            .or_insert_with(|| format!("{what} {}:{}", at.file(), at.line()).leak())
    };
    tally(name);
}

/// Runs a route search as stage `name` and its later stages. The stages
/// end with the search, also when it unwinds.
#[cfg(native_stubs)]
pub(crate) fn stages<T>(name: &'static str, search: impl FnOnce() -> T) -> T {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            stage_end();
        }
    }
    stage(name);
    let _end = End;
    search()
}

/// Ends the running route search stage on this thread and hands the
/// stage times to the profile.
#[cfg(native_stubs)]
fn stage_end() {
    if let Some(profile) = PROFILE.get_or_init(Profile::from_env) {
        profile.close_stages();
    }
}

fn open_call() -> bool {
    // Calls are open only while the profile is on.
    NESTED
        .try_with(|nested| !nested.borrow().is_empty())
        .unwrap_or(false)
}

fn worked() -> u64 {
    WORKED.try_with(std::cell::Cell::get).unwrap_or(0)
}

/// Runs a scheduler suspension of the current task worker. Its duration,
/// less any [`working`] section inside it, is excluded from the open
/// generated calls on this thread.
pub(crate) fn blocked<T>(operation: impl FnOnce() -> T) -> T {
    if !open_call() {
        return operation();
    }
    let worked_before = worked();
    let start = Instant::now();
    let result = operation();
    let waited =
        saturating_ns(start.elapsed()).saturating_sub(worked().saturating_sub(worked_before));
    let _ = NESTED.try_with(|nested| {
        if let Some(top) = nested.borrow_mut().last_mut() {
            top.blocked = top.blocked.saturating_add(waited);
        }
    });
    result
}

/// Native work done inside [`blocked`] with the task's permit released,
/// such as an external render or load. It stays in the open call's time.
pub(crate) fn working<T>(operation: impl FnOnce() -> T) -> T {
    if !open_call() {
        return operation();
    }
    let start = Instant::now();
    let result = operation();
    let elapsed = saturating_ns(start.elapsed());
    let _ = WORKED.try_with(|worked| worked.set(worked.get().saturating_add(elapsed)));
    result
}

impl Profile {
    fn from_env() -> Option<Self> {
        let path = std::env::var_os("OPENHOOD_NATIVE_PROFILE").filter(|path| !path.is_empty())?;
        Some(Self::new(PathBuf::from(path)))
    }

    fn new(report: PathBuf) -> Self {
        let mut frames = OsString::from(report.as_os_str());
        frames.push(".frames.csv");
        let frame_log = match File::create(&frames) {
            Ok(file) => {
                let mut log = BufWriter::new(file);
                let _ = writeln!(
                    log,
                    "frame,simulation_us,native_us,other_us,native_calls,captured_calls"
                );
                Some(log)
            }
            Err(error) => {
                let _ = writeln!(
                    io::stderr(),
                    "native profile could not create {}: {error}",
                    PathBuf::from(frames).display()
                );
                None
            }
        };
        Self {
            report,
            writing: Mutex::new(()),
            outer_ns: AtomicU64::new(0),
            outer_calls: AtomicU64::new(0),
            state: Mutex::new(State {
                entries: Vec::new(),
                stages: HashMap::new(),
                frames: Frames::default(),
                frame_log,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the running stage on this thread and adds the stage times.
    #[cfg(native_stubs)]
    fn close_stages(&self) {
        if !stages_on() {
            return;
        }
        let done = STAGES.try_with(|stages| {
            let mut stages = stages.borrow_mut();
            stages.close(Instant::now());
            std::mem::take(&mut stages.done)
        });
        if let Some(done) = done.ok().filter(|done| !done.is_empty()) {
            self.add_stages(done);
        }
    }

    #[cfg(native_stubs)]
    fn add_stages(&self, done: Vec<Entry>) {
        let mut state = self.lock();
        for stage in done {
            let entry = state.stages.entry(stage.function).or_insert(Entry {
                class: "stage",
                function: stage.function,
                ..Entry::default()
            });
            entry.calls += stage.calls;
            entry.total_ns = entry.total_ns.saturating_add(stage.total_ns);
            entry.self_ns = entry.total_ns;
            entry.max_ns = entry.max_ns.max(stage.max_ns);
        }
    }

    fn frame(&self, simulation_us: u64, captured: u64) {
        let native_ns = self.outer_ns.swap(0, Ordering::Relaxed);
        let calls = self.outer_calls.swap(0, Ordering::Relaxed);
        let mut state = self.lock();
        let frames = &mut state.frames;
        frames.count += 1;
        frames.simulation_us = frames.simulation_us.saturating_add(simulation_us);
        frames.native_ns = frames.native_ns.saturating_add(native_ns);
        frames.native_calls = frames.native_calls.saturating_add(calls);
        frames.captured_calls = frames.captured_calls.saturating_add(captured);
        let count = frames.count;
        let native_us = native_ns / 1000;
        if let Some(log) = state.frame_log.as_mut() {
            let other = simulation_us.saturating_sub(native_us);
            let _ = writeln!(
                log,
                "{count},{simulation_us},{native_us},{other},{calls},{captured}"
            );
        }
        if count % REPORT_EVERY == 0 {
            drop(state);
            self.write();
        }
    }

    /// Flushes the frame lines, then renders and replaces the table outside
    /// the state lock so stubs on other threads are not held up.
    fn write(&self) {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let (frames, entries, stages) = {
            let mut state = self.lock();
            if let Some(log) = state.frame_log.as_mut() {
                let _ = log.flush();
            }
            let stages: Vec<Entry> = state.stages.values().copied().collect();
            (state.frames.clone(), state.entries.clone(), stages)
        };
        let text = render(&frames, &entries, &stages);
        let mut partial = OsString::from(self.report.as_os_str());
        partial.push(".tmp");
        let partial = PathBuf::from(partial);
        let result =
            std::fs::write(&partial, text).and_then(|()| std::fs::rename(&partial, &self.report));
        if let Err(error) = result {
            let _ = writeln!(
                io::stderr(),
                "native profile could not write {}: {error}",
                self.report.display()
            );
        }
    }
}

fn saturating_ns(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

/// Merges aliases of one entry point and ranks them by self time.
pub(crate) fn ranked(entries: &[Entry]) -> Vec<Entry> {
    let mut merged: HashMap<(&str, &str), Entry> = HashMap::new();
    for entry in entries.iter().filter(|entry| entry.calls > 0) {
        let total = merged
            .entry((entry.class, entry.function))
            .or_insert(Entry {
                class: entry.class,
                function: entry.function,
                ..Entry::default()
            });
        total.calls += entry.calls;
        total.total_ns = total.total_ns.saturating_add(entry.total_ns);
        total.self_ns = total.self_ns.saturating_add(entry.self_ns);
        total.max_ns = total.max_ns.max(entry.max_ns);
    }
    let mut ranked: Vec<_> = merged.into_values().collect();
    ranked.sort_unstable_by(|a, b| {
        (b.self_ns, b.total_ns, a.class, a.function)
            .cmp(&(a.self_ns, a.total_ns, b.class, b.function))
    });
    ranked
}

fn render(frames: &Frames, entries: &[Entry], stages: &[Entry]) -> String {
    use std::fmt::Write as _;
    let ms = |ns: u64| ns as f64 / 1e6;
    let simulation_ns = frames.simulation_us.saturating_mul(1000);
    let share = |ns: u64| {
        if simulation_ns == 0 {
            0.
        } else {
            100. * ns as f64 / simulation_ns as f64
        }
    };
    let mut text = String::new();
    let _ = writeln!(text, "# OpenHood native profile");
    let _ = writeln!(text, "frames\t{}", frames.count);
    let _ = writeln!(text, "simulation_ms\t{:.1}", ms(simulation_ns));
    let _ = writeln!(
        text,
        "native_ms\t{:.1}\t{:.1}%",
        ms(frames.native_ns),
        share(frames.native_ns)
    );
    let other = simulation_ns.saturating_sub(frames.native_ns);
    let _ = writeln!(text, "other_ms\t{:.1}\t{:.1}%", ms(other), share(other));
    let _ = writeln!(text, "native_calls\t{}", frames.native_calls);
    let _ = writeln!(text, "captured_calls\t{}", frames.captured_calls);
    let _ = writeln!(
        text,
        "rank\tself_ms\tself_%\ttotal_ms\tcalls\tmean_us\tmax_us\tclass\tfunction"
    );
    for (rank, entry) in ranked(entries).iter().enumerate() {
        let _ = writeln!(
            text,
            "{}\t{:.3}\t{:.2}\t{:.3}\t{}\t{:.2}\t{:.1}\t{}\t{}",
            rank + 1,
            ms(entry.self_ns),
            share(entry.self_ns),
            ms(entry.total_ns),
            entry.calls,
            entry.total_ns as f64 / entry.calls as f64 / 1e3,
            entry.max_ns as f64 / 1e3,
            entry.class,
            entry.function
        );
    }
    if !stages.is_empty() {
        let _ = writeln!(text, "stage\ttotal_ms\tcalls\tmean_us\tmax_us\tname");
        for entry in ranked(stages) {
            let _ = writeln!(
                text,
                "stage\t{:.3}\t{}\t{:.2}\t{:.1}\t{}",
                ms(entry.total_ns),
                entry.calls,
                entry.total_ns as f64 / entry.calls as f64 / 1e3,
                entry.max_ns as f64 / 1e3,
                entry.function
            );
        }
    }
    text
}

/// Ends one live frame whose simulation step took `simulation_us`.
#[no_mangle]
pub extern "system" fn oh_native_profile_frame_v1(simulation_us: u64) {
    if let Some(profile) = PROFILE.get_or_init(Profile::from_env) {
        #[cfg(native_stubs)]
        let captured = crate::tasks::control::captured_calls();
        #[cfg(not(native_stubs))]
        let captured = 0;
        profile.frame(simulation_us, captured);
    }
}

/// Writes the ranked table and the buffered frame lines now.
#[no_mangle]
pub extern "system" fn oh_native_profile_flush_v1() {
    if let Some(profile) = PROFILE.get_or_init(Profile::from_env) {
        profile.write();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaked(report: PathBuf) -> &'static Profile {
        Box::leak(Box::new(Profile::new(report)))
    }

    #[test]
    fn a_stage_runs_until_the_next_one_and_repeats_add_up() {
        let start = Instant::now();
        let at = |ms| start + std::time::Duration::from_millis(ms);
        let mut stages = Stages {
            current: Some(("a", start)),
            done: Vec::new(),
        };
        stages.close(at(2));
        stages.current = Some(("b", at(2)));
        stages.close(at(3));
        stages.current = Some(("a", at(3)));
        stages.close(at(7));
        let a = &stages.done[0];
        assert_eq!(
            (a.function, a.calls, a.total_ns, a.max_ns),
            ("a", 2, 6_000_000, 4_000_000)
        );
        let b = &stages.done[1];
        assert_eq!((b.function, b.calls, b.total_ns), ("b", 1, 1_000_000));
        assert!(stages.current.is_none());
        stages.close(at(9));
        assert_eq!(stages.done.len(), 2);
    }

    fn call(profile: &'static Profile, slot: u32, function: &'static str) -> Call {
        NESTED.with(|nested| nested.borrow_mut().push(Open::default()));
        Call {
            profile,
            slot,
            class: "ScriptCore.Test",
            function,
            start: Instant::now(),
        }
    }

    #[test]
    fn nested_calls_split_self_time_and_count_the_outer_call_once() {
        let dir = tempfile::tempdir().unwrap();
        let profile = leaked(dir.path().join("profile.tsv"));
        {
            let _outer = call(profile, 3, "Outer");
            std::thread::sleep(std::time::Duration::from_millis(2));
            {
                let _inner = call(profile, 1, "Inner");
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
        }
        {
            // An alias of the same entry point merges into one row.
            let _alias = call(profile, 7, "Inner");
        }
        let state = profile.lock();
        let rows = ranked(&state.entries);
        let outer = rows.iter().find(|row| row.function == "Outer").unwrap();
        let inner = rows.iter().find(|row| row.function == "Inner").unwrap();
        assert_eq!((outer.calls, inner.calls), (1, 2));
        assert!(inner.total_ns >= 4_000_000);
        assert!(outer.total_ns >= inner.total_ns);
        assert!(outer.self_ns <= outer.total_ns - 4_000_000);
        assert!(outer.self_ns >= 2_000_000);
        drop(state);
        // Outer plus the alias are outermost; the nested call is not.
        assert_eq!(profile.outer_calls.load(Ordering::Relaxed), 2);
        let outer_ns = profile.outer_ns.load(Ordering::Relaxed);
        assert!(outer_ns >= 6_000_000);
        NESTED.with(|nested| assert!(nested.borrow().is_empty()));
    }

    /// Sleeps and returns how long that really took. On a loaded machine it is
    /// much longer than asked, so a test takes its upper bounds from this.
    fn slept(time: std::time::Duration) -> u64 {
        let start = Instant::now();
        std::thread::sleep(time);
        saturating_ns(start.elapsed())
    }

    #[test]
    fn a_scheduler_wait_inside_nested_calls_reaches_no_native_time() {
        let dir = tempfile::tempdir().unwrap();
        let profile = leaked(dir.path().join("profile.tsv"));
        let wait = std::time::Duration::from_millis(40);
        let start = Instant::now();
        let waited = {
            let _outer = call(profile, 0, "Simulator_Run");
            {
                let _sleep = call(profile, 1, "Simulator_SleepImpl");
                blocked(|| slept(wait))
            }
        };
        let most = saturating_ns(start.elapsed()) - waited;
        // Outside any open call the wait is simply run.
        assert_eq!(blocked(|| 7), 7);
        let outer_ns = profile.outer_ns.load(Ordering::Relaxed);
        assert!(outer_ns <= most, "{outer_ns} {most}");
        let state = profile.lock();
        for row in ranked(&state.entries) {
            assert!(row.total_ns <= most, "{row:?} {most}");
            assert!(row.self_ns <= row.total_ns, "{row:?}");
            assert!(row.max_ns <= most, "{row:?} {most}");
        }
        drop(state);
        NESTED.with(|nested| assert!(nested.borrow().is_empty()));
    }

    #[test]
    fn work_done_while_blocked_keeps_its_native_time() {
        let dir = tempfile::tempdir().unwrap();
        let profile = leaked(dir.path().join("profile.tsv"));
        let step = std::time::Duration::from_millis(50);
        let start = Instant::now();
        let (waited, nested) = {
            let _load = call(profile, 0, "Load");
            blocked(|| {
                let before = slept(step);
                let nested = working(|| {
                    let _inner = call(profile, 1, "Inner");
                    slept(step)
                });
                working(|| std::thread::sleep(step));
                (before + slept(step), nested)
            })
        };
        let most = saturating_ns(start.elapsed()) - waited;
        let outer_ns = profile.outer_ns.load(Ordering::Relaxed);
        // Two working sections count; the two waits around them do not.
        // A counted wait or a nested call counted twice exceeds what is left
        // of the whole time without the waits.
        let expected = 100_000_000..=most;
        assert!(expected.contains(&outer_ns), "{outer_ns} {most}");
        let state = profile.lock();
        let rows = ranked(&state.entries);
        let load = rows.iter().find(|row| row.function == "Load").unwrap();
        let inner = rows.iter().find(|row| row.function == "Inner").unwrap();
        assert!(expected.contains(&load.total_ns), "{load:?} {most}");
        assert!(inner.total_ns >= 50_000_000, "{inner:?}");
        assert!(
            (50_000_000..=most - nested).contains(&load.self_ns),
            "{load:?} {most} {nested}"
        );
    }

    #[test]
    fn frames_split_simulation_time_and_write_the_table() {
        let dir = tempfile::tempdir().unwrap();
        let report = dir.path().join("profile.tsv");
        let profile = leaked(report.clone());
        drop(call(profile, 0, "GameUtils_GetWorldType"));
        profile.outer_ns.store(3_000_000, Ordering::Relaxed);
        profile.frame(10_000, 40);
        profile.frame(500, 2);
        profile.write();
        assert!(!dir.path().join("profile.tsv.tmp").exists());
        let frames = std::fs::read_to_string(dir.path().join("profile.tsv.frames.csv")).unwrap();
        assert_eq!(
            frames,
            "frame,simulation_us,native_us,other_us,native_calls,captured_calls\n1,10000,3000,7000,1,40\n2,500,0,500,0,2\n"
        );
        let table = std::fs::read_to_string(report).unwrap();
        assert!(table.contains("frames\t2\n"), "{table}");
        assert!(table.contains("captured_calls\t42\n"), "{table}");
        assert!(table.contains("simulation_ms\t10.5\n"), "{table}");
        assert!(table.contains("native_ms\t3.0\t28.6%\n"), "{table}");
        assert!(
            table.contains("\tScriptCore.Test\tGameUtils_GetWorldType\n"),
            "{table}"
        );
    }

    #[test]
    fn ranking_orders_by_self_time_then_name() {
        let row = |function, self_ns| Entry {
            class: "C",
            function,
            calls: 1,
            total_ns: self_ns,
            self_ns,
            max_ns: self_ns,
        };
        let rows = ranked(&[row("B", 5), Entry::default(), row("A", 5), row("C", 9)]);
        let names: Vec<_> = rows.iter().map(|row| row.function).collect();
        assert_eq!(names, ["C", "A", "B"]);
    }

    /// `cargo test -p oh-scriptcore --lib native_profile -- --ignored --nocapture`
    #[test]
    #[ignore = "timing only"]
    fn guard_cost() {
        const N: u32 = 2_000_000;
        let off = Instant::now();
        for slot in 0..N {
            // The process-wide profile is off unless the variable is set.
            std::hint::black_box(enter(slot % 64, "C", "F"));
        }
        let off = off.elapsed();
        let dir = tempfile::tempdir().unwrap();
        let profile = leaked(dir.path().join("profile.tsv"));
        let on = Instant::now();
        for slot in 0..N {
            drop(std::hint::black_box(call(profile, slot % 64, "F")));
        }
        let on = on.elapsed();
        println!(
            "guard off {:.1} ns/call, on {:.1} ns/call",
            off.as_nanos() as f64 / f64::from(N),
            on.as_nanos() as f64 / f64::from(N)
        );
    }
}
