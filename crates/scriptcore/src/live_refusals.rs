//! What a live session does after a native call that has no implementation.
//!
//! A game that a player started goes on. A check stops, because everything
//! after such a call rests on a refused answer. A scouting session, see
//! [`crate::save_stream_bridge`], goes on as well and reports more.

use std::collections::btree_map::{BTreeMap, Entry};
use std::ffi::OsString;
use std::ops::{Deref, DerefMut};
#[cfg(native_stubs)]
use std::sync::OnceLock;
#[cfg(native_stubs)]
use std::thread::{self, ThreadId};

/// The variables of a measurement.
const PROFILES: [&str; 4] = [
    "OPENHOOD_BOOT_SAVED_PROFILE",
    "OPENHOOD_BOOT_PROFILE",
    "OPENHOOD_BOOT_MONO_PROFILE",
    "OPENHOOD_NATIVE_PROFILE",
];

/// Whether a player plays this session, so that a refusal must not end it.
/// This is the only place that tells such a game from a check.
fn played(variable: impl Fn(&str) -> Option<OsString>) -> bool {
    let given = |name: &str| variable(name).is_some_and(|value| !value.is_empty());
    let is = |name: &str, wanted: &str| variable(name).is_some_and(|value| value == wanted);
    is("OPENHOOD_BOOT_LIVE", "1")
        && !given("OPENHOOD_LIVE_INPUT")
        && !PROFILES.into_iter().any(given)
        && !is("OPENHOOD_LIVE_CONTINUE", "0")
        && !is("OPENHOOD_LIVE_CONTINUE", "1")
}

/// [`played`] for this process.
#[cfg(native_stubs)]
pub(crate) fn keeps_playing() -> bool {
    static PLAYED: OnceLock<bool> = OnceLock::new();
    *PLAYED.get_or_init(|| played(|name| std::env::var_os(name)))
}

/// Tells the managed host whether a refusal in play leaves the game running.
#[cfg(native_stubs)]
#[no_mangle]
pub extern "system" fn oh_live_keeps_playing() -> i32 {
    i32::from(keeps_playing())
}

/// Logs a refusal, whose name is UTF-16 with a final zero, with the managed
/// stack. It runs under the lock of the reader: it must not call back.
#[cfg(native_stubs)]
type Trace = extern "system" fn(entry: *const u16);
#[cfg(native_stubs)]
static TRACE: OnceLock<(ThreadId, Trace)> = OnceLock::new();

/// Starts the log of refusals, once the world of a played game is live. The
/// caller is the driver thread, which also runs the handlers of the interface.
#[cfg(native_stubs)]
#[no_mangle]
pub extern "system" fn oh_live_trace_refusals(trace: Option<Trace>) -> i32 {
    let driver = thread::current().id();
    i32::from(trace.is_some_and(|trace| TRACE.set((driver, trace)).is_ok()))
}

#[cfg(native_stubs)]
fn first_refusal(entry: &str) {
    let Some(&(driver, trace)) = TRACE.get() else {
        return;
    };
    // Any other thread may be unknown to the managed runtime.
    if thread::current().id() != driver && crate::tasks::oh_task_current() == 0 {
        eprintln!("LIVE_REFUSED entry={entry} outside of the scripts");
        return;
    }
    let name: Vec<u16> = entry.encode_utf16().chain([0]).collect();
    trace(name.as_ptr());
}

#[cfg(not(native_stubs))]
fn first_refusal(_: &str) {}

/// The refused calls of a world with their counts.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Refusals(BTreeMap<&'static str, usize>);

impl Refusals {
    /// The count of a refused call. The first one of its name is logged.
    pub(crate) fn entry(&mut self, name: &'static str) -> Entry<'_, &'static str, usize> {
        if !self.0.contains_key(name) {
            first_refusal(name);
        }
        self.0.entry(name)
    }

    /// What a session logs again only when it changes. A played game would
    /// otherwise print a line per frame for a call that keeps being refused.
    pub(crate) fn log_key(&self, line: &str, played: bool) -> String {
        if played {
            return format!("{:?}", self.0.keys());
        }
        line.to_owned()
    }
}

impl Deref for Refusals {
    type Target = BTreeMap<&'static str, usize>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Refusals {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_played(set: &[(&str, &str)]) -> bool {
        played(|name| {
            let found = set.iter().rev().find(|(key, _)| *key == name);
            found.map(|(_, value)| (*value).into())
        })
    }

    #[test]
    fn only_a_window_without_a_script_or_a_measurement_is_played() {
        let window = ("OPENHOOD_BOOT_LIVE", "1");
        assert!(is_played(&[window]));
        assert!(is_played(&[window, ("OPENHOOD_LIVE_INPUT", "")]));
        assert!(!is_played(&[]), "no window");
        assert!(!is_played(&[window, ("OPENHOOD_LIVE_INPUT", "input.txt")]));
        for profile in PROFILES {
            assert!(!is_played(&[window, (profile, "1")]), "{profile}");
        }
    }

    #[test]
    fn the_variable_makes_any_session_strict_or_a_scouting_one() {
        let window = ("OPENHOOD_BOOT_LIVE", "1");
        assert!(!is_played(&[window, ("OPENHOOD_LIVE_CONTINUE", "0")]));
        assert!(!is_played(&[window, ("OPENHOOD_LIVE_CONTINUE", "1")]));
    }

    #[test]
    fn a_played_game_logs_a_repeated_refusal_once() {
        let mut refusals = Refusals::default();
        *refusals.entry("First").or_default() += 1;
        let (played, scouted) = (refusals.log_key("1", true), refusals.log_key("1", false));
        *refusals.entry("First").or_default() += 1;
        assert_eq!(refusals.log_key("2", true), played);
        assert_ne!(refusals.log_key("2", false), scouted);
        *refusals.entry("Second").or_default() += 1;
        assert_ne!(refusals.log_key("3", true), played);
    }
}
