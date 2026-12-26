//! Report of a scouting session: every refused native call with its
//! arguments and the object whose script asked for it.
//!
//! The refusals stay counted in the reader, so such a session never passes
//! for a clean one. A normal session does not listen.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread::{self, ThreadId};

use serde_json::Value;

type Counts = BTreeMap<&'static str, usize>;

/// Lines printed per entry point; the counts of the session go on.
const LINES_PER_ENTRY: usize = 4096;

static LISTENING: AtomicBool = AtomicBool::new(false);
static JOURNAL: Mutex<Option<Journal>> = Mutex::new(None);

#[derive(Default)]
struct Journal {
    step: String,
    /// The last call of each thread: a refusal belongs to the call before it.
    calls: HashMap<ThreadId, (String, Vec<Value>)>,
    known: Counts,
    lines: Counts,
}

impl Journal {
    /// The lines for what was refused since the last look at the counts.
    fn refusals(&mut self, counts: &Counts, thread: ThreadId) -> Vec<String> {
        if *counts == self.known {
            return Vec::new();
        }
        let mut found = Vec::new();
        for (&entry, &count) in counts {
            let new = count.saturating_sub(self.known.get(entry).copied().unwrap_or_default());
            let printed = self.lines.entry(entry).or_default();
            if new == 0 || *printed >= LINES_PER_ENTRY {
                continue;
            }
            *printed += 1;
            // An entry may be counted under a name of its own; then the
            // thread's last call is the nearest thing known.
            let call = self
                .calls
                .values()
                .find(|(function, _)| function == entry)
                .or_else(|| self.calls.get(&thread));
            let call = call.map_or_else(
                || "unknown".to_owned(),
                |(function, arguments)| format!("{function}{}", Value::from(arguments.clone())),
            );
            found.push(format!(
                "SCOUT_REFUSED step={} entry={entry} new={new} call={call}",
                self.step
            ));
        }
        self.known.clone_from(counts);
        found
    }
}

fn with_journal(change: impl FnOnce(&mut Journal)) {
    if let Ok(mut journal) = JOURNAL.lock() {
        change(journal.get_or_insert_with(Journal::default));
    }
}

/// Starts the report of this process.
#[cfg(native_stubs)]
pub(crate) fn listen() {
    LISTENING.store(true, Ordering::Release);
}

pub(crate) fn listening() -> bool {
    LISTENING.load(Ordering::Acquire)
}

/// Prints what was refused since the last look.
pub(super) fn observe(counts: &Counts) {
    if !listening() {
        return;
    }
    with_journal(|journal| {
        for line in journal.refusals(counts, thread::current().id()) {
            eprintln!("{line}");
        }
    });
}

#[cfg(native_stubs)]
fn observe_active() {
    if let Ok(readers) = super::READERS.read() {
        if let Some(reader) = readers.active.as_ref() {
            observe(&reader.unimplemented);
        }
    }
}

/// Names the object or the stage whose calls follow.
#[cfg(native_stubs)]
pub(crate) fn step(name: String) {
    observe_active();
    with_journal(|journal| journal.step = name);
}

/// Remembers a call that is about to be answered.
#[cfg(native_stubs)]
pub(crate) fn note_call(function: &str, arguments: &[Value]) {
    observe_active();
    with_journal(|journal| {
        let call = (function.to_owned(), arguments.to_vec());
        journal.calls.insert(thread::current().id(), call);
    });
}

/// Names the call that made a loading object give up its turn.
#[cfg(native_stubs)]
pub(crate) fn waited(task: u64) {
    if !listening() {
        return;
    }
    with_journal(|journal| {
        if journal.step.starts_with("InitObjects") {
            let call = journal.calls.get(&thread::current().id());
            eprintln!(
                "SCOUT_WAIT task={task:016X} step={} call={call:?}",
                journal.step
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_refusal_names_its_object_and_the_arguments_of_its_call() {
        let here = thread::current().id();
        let mut journal = Journal {
            step: "InitObjects 151/13509".to_owned(),
            ..Journal::default()
        };
        assert!(journal.refusals(&Counts::new(), here).is_empty());

        let call = ("Objects_Ask".to_owned(), vec![json!(7), json!(false)]);
        journal.calls.insert(here, call);
        let mut counts = Counts::from([("Objects_Ask", 1)]);
        assert_eq!(
            journal.refusals(&counts, here),
            ["SCOUT_REFUSED step=InitObjects 151/13509 entry=Objects_Ask new=1 call=Objects_Ask[7,false]"]
        );
        assert!(journal.refusals(&counts, here).is_empty(), "told once");

        // A name that is no entry point is told with the call around it.
        counts.insert("Audio_Mixer", 2);
        assert_eq!(
            journal.refusals(&counts, here),
            ["SCOUT_REFUSED step=InitObjects 151/13509 entry=Audio_Mixer new=2 call=Objects_Ask[7,false]"]
        );
    }

    #[test]
    fn the_lines_of_one_entry_are_limited_and_others_go_on() {
        let here = thread::current().id();
        let mut journal = Journal::default();
        let told = (1..=LINES_PER_ENTRY + 10)
            .map(|count| journal.refusals(&Counts::from([("A", count)]), here).len())
            .sum::<usize>();
        assert_eq!(told, LINES_PER_ENTRY);
        let counts = Counts::from([("A", LINES_PER_ENTRY + 11), ("B", 1)]);
        assert_eq!(journal.refusals(&counts, here).len(), 1);
    }
}
