//! Carries the questions about doors whose walls are down from the frames to the thread
//! that runs the steps. The answer can come from a script, so nobody asks while a frame
//! is drawn: the scripts would run beside a step, with the locks of the frame held.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use oh_scriptcore::lot_focus::{DoorRuleV1, DoorStaysV1};

#[derive(Default)]
struct State {
    ask: Option<(DoorRuleV1, DoorStaysV1)>,
    /// The lot and the rule that the doors below belong to.
    of: (u64, u64),
    waiting: Vec<u64>,
    answers: Vec<(u64, bool)>,
}

#[derive(Clone, Default)]
pub(super) struct Doors(Arc<Mutex<State>>);

impl Doors {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn connect(&self, ask: (DoorRuleV1, DoorStaysV1)) {
        self.lock().ask = Some(ask);
    }

    /// The answers that came under this rule. Others are of no use any more.
    pub(super) fn take_answers(&self, lot: u64, rule: u64) -> Vec<(u64, bool)> {
        let mut state = self.lock();
        let answers = std::mem::take(&mut state.answers);
        if state.of == (lot, rule) {
            answers
        } else {
            Vec::new()
        }
    }

    /// Replaces the doors that wait with those of the last frame.
    pub(super) fn wait(&self, lot: u64, rule: u64, mut doors: Vec<u64>) {
        let mut state = self.lock();
        if state.of != (lot, rule) {
            state.of = (lot, rule);
            state.answers.clear();
        }
        doors.retain(|door| !state.answers.iter().any(|(known, _)| known == door));
        state.waiting = doors;
    }

    /// Asks about the doors that wait. Only the thread that runs the steps calls this,
    /// between two of them, so no step, save or load is running. A door that cannot be
    /// asked about now waits again after the next frame.
    pub(super) fn ask(&self) {
        let (doors, of, ask) = {
            let mut state = self.lock();
            (std::mem::take(&mut state.waiting), state.of, state.ask)
        };
        let Some((rule, stays)) = ask.filter(|_| !doors.is_empty()) else {
            return;
        };
        if rule(of.0) != of.1 {
            return;
        }
        let answers: Vec<_> = (doors.into_iter())
            .map(|door| (door, stays(door)))
            .filter(|&(_, answer)| answer >= 0)
            .map(|(door, answer)| (door, answer != 0))
            .collect();
        let mut state = self.lock();
        if state.of == of {
            state.answers.extend(answers);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    thread_local! {
        static ASKED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
        static RULE: Cell<u64> = const { Cell::new(5) };
        static DOORS: RefCell<Doors> = RefCell::default();
    }

    extern "system" fn rule(_: u64) -> u64 {
        RULE.get()
    }

    /// Door 1 stays, door 2 hides, and door 3 has no answer yet.
    extern "system" fn stays(door: u64) -> i32 {
        DOORS.with_borrow(|doors| assert!(doors.0.try_lock().is_ok(), "asked under the lock"));
        ASKED.with_borrow_mut(|asked| asked.push(door));
        [1, 0, -1][door as usize - 1]
    }

    #[test]
    fn frames_only_report_doors_and_each_is_asked_about_once_between_steps() {
        let doors = Doors::default();
        DOORS.set(doors.clone());
        doors.wait(7, 5, vec![1]);
        doors.ask();
        doors.connect((rule, stays));
        assert!(ASKED.take().is_empty());

        doors.wait(7, 5, vec![1, 2, 3]);
        assert!(doors.take_answers(7, 5).is_empty());
        assert!(ASKED.take().is_empty(), "a frame asked");
        doors.ask();
        assert_eq!(ASKED.take(), [1, 2, 3]);
        doors.ask();
        assert!(ASKED.take().is_empty());
        // A redraw during the step reports the doors again before the answers are read.
        doors.wait(7, 5, vec![1, 2, 3, 1]);
        assert_eq!(doors.take_answers(7, 5), [(1, true), (2, false)]);
        doors.ask();
        assert_eq!(ASKED.take(), [3]);
        assert!(doors.take_answers(7, 5).is_empty());
    }

    #[test]
    fn a_question_or_an_answer_does_not_outlive_its_rule_and_lot() {
        let doors = Doors::default();
        DOORS.set(doors.clone());
        doors.connect((rule, stays));
        doors.wait(7, 4, vec![1]);
        doors.ask();
        assert!(
            ASKED.take().is_empty(),
            "the rule has changed since the frame"
        );
        for (lot, now) in [(7, 6), (8, 5)] {
            doors.wait(7, 5, vec![1]);
            doors.ask();
            assert_eq!(ASKED.take(), [1]);
            assert!(doors.take_answers(lot, now).is_empty());
            assert!(doors.take_answers(7, 5).is_empty());
        }
        doors.wait(7, 5, vec![1]);
        doors.ask();
        doors.wait(8, 5, vec![2]);
        assert!(doors.take_answers(8, 5).is_empty());
    }
}
