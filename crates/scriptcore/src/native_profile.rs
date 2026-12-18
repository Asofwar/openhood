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
}

struct State {
    /// Indexed by the generated function number.
    entries: Vec<Entry>,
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
                let _ = writeln!(log, "frame,simulation_us,native_us,other_us,native_calls");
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
                frames: Frames::default(),
                frame_log,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn frame(&self, simulation_us: u64) {
        let native_ns = self.outer_ns.swap(0, Ordering::Relaxed);
        let calls = self.outer_calls.swap(0, Ordering::Relaxed);
        let mut state = self.lock();
        let frames = &mut state.frames;
        frames.count += 1;
        frames.simulation_us = frames.simulation_us.saturating_add(simulation_us);
        frames.native_ns = frames.native_ns.saturating_add(native_ns);
        frames.native_calls = frames.native_calls.saturating_add(calls);
        let count = frames.count;
        let native_us = native_ns / 1000;
        if let Some(log) = state.frame_log.as_mut() {
            let other = simulation_us.saturating_sub(native_us);
            let _ = writeln!(log, "{count},{simulation_us},{native_us},{other},{calls}");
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
        let (frames, entries) = {
            let mut state = self.lock();
            if let Some(log) = state.frame_log.as_mut() {
                let _ = log.flush();
            }
            (state.frames.clone(), state.entries.clone())
        };
        let text = render(&frames, &entries);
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

fn render(frames: &Frames, entries: &[Entry]) -> String {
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
    text
}

/// Ends one live frame whose simulation step took `simulation_us`.
#[no_mangle]
pub extern "system" fn oh_native_profile_frame_v1(simulation_us: u64) {
    if let Some(profile) = PROFILE.get_or_init(Profile::from_env) {
        profile.frame(simulation_us);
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

    #[test]
    fn a_scheduler_wait_inside_nested_calls_reaches_no_native_time() {
        let dir = tempfile::tempdir().unwrap();
        let profile = leaked(dir.path().join("profile.tsv"));
        let wait = std::time::Duration::from_millis(40);
        {
            let _outer = call(profile, 0, "Simulator_Run");
            {
                let _sleep = call(profile, 1, "Simulator_SleepImpl");
                blocked(|| std::thread::sleep(wait));
            }
        }
        // Outside any open call the wait is simply run.
        assert_eq!(blocked(|| 7), 7);
        let outer_ns = profile.outer_ns.load(Ordering::Relaxed);
        assert!(outer_ns < 20_000_000, "{outer_ns}");
        let state = profile.lock();
        for row in ranked(&state.entries) {
            assert!(row.total_ns < 20_000_000, "{row:?}");
            assert!(row.self_ns <= row.total_ns, "{row:?}");
            assert!(row.max_ns < 20_000_000, "{row:?}");
        }
        drop(state);
        NESTED.with(|nested| assert!(nested.borrow().is_empty()));
    }

    #[test]
    fn work_done_while_blocked_keeps_its_native_time() {
        let dir = tempfile::tempdir().unwrap();
        let profile = leaked(dir.path().join("profile.tsv"));
        let step = std::time::Duration::from_millis(50);
        {
            let _load = call(profile, 0, "Load");
            blocked(|| {
                std::thread::sleep(step);
                working(|| {
                    let _inner = call(profile, 1, "Inner");
                    std::thread::sleep(step);
                });
                working(|| std::thread::sleep(step));
                std::thread::sleep(step);
            });
        }
        let outer_ns = profile.outer_ns.load(Ordering::Relaxed);
        // Two working sections count; the two waits around them do not.
        // The upper bounds leave room for a loaded machine but stay below the
        // totals that counting a wait or the nested call twice would give.
        assert!((100_000_000..170_000_000).contains(&outer_ns), "{outer_ns}");
        let state = profile.lock();
        let rows = ranked(&state.entries);
        let load = rows.iter().find(|row| row.function == "Load").unwrap();
        let inner = rows.iter().find(|row| row.function == "Inner").unwrap();
        assert!(
            load.total_ns >= 100_000_000 && load.total_ns < 170_000_000,
            "{load:?}"
        );
        assert!(inner.total_ns >= 50_000_000, "{inner:?}");
        assert!(
            load.self_ns >= 50_000_000 && load.self_ns < 95_000_000,
            "{load:?}"
        );
    }

    #[test]
    fn frames_split_simulation_time_and_write_the_table() {
        let dir = tempfile::tempdir().unwrap();
        let report = dir.path().join("profile.tsv");
        let profile = leaked(report.clone());
        drop(call(profile, 0, "GameUtils_GetWorldType"));
        profile.outer_ns.store(3_000_000, Ordering::Relaxed);
        profile.frame(10_000);
        profile.frame(500);
        profile.write();
        assert!(!dir.path().join("profile.tsv.tmp").exists());
        let frames = std::fs::read_to_string(dir.path().join("profile.tsv.frames.csv")).unwrap();
        assert_eq!(
            frames,
            "frame,simulation_us,native_us,other_us,native_calls\n1,10000,3000,7000,1\n2,500,0,500,0\n"
        );
        let table = std::fs::read_to_string(report).unwrap();
        assert!(table.contains("frames\t2\n"), "{table}");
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
