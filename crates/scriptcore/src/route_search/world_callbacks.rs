//! Managed portal queries for one route. No borrowed world may survive a
//! call to the managed event handler, which may in turn read the save.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, PoisonError},
};

use super::{
    planner::portal_state::{DISCOURAGED, LOCKED, UNLOCKED},
    world::SavedSearchWorld,
};
use crate::route_plan::Unsupported;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PortalQuery {
    pub(crate) lot: u64,
    pub(crate) router: u64,
    pub(crate) owner: u64,
    pub(crate) from: u16,
    pub(crate) to: u16,
    pub(crate) initially_locked: bool,
}

/// What one [`PortalCalls::answer`] asked and why it stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Batch {
    pub(crate) asked: usize,
    pub(crate) end: BatchEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchEnd {
    /// Every guessed question was asked and answered as guessed.
    Done,
    /// An answer differed from its guess, so the guessed pass was wasted.
    Mismatch,
    /// The world may have changed before a further question.
    Changed,
}

/// Managed answers kept across route calls, only to guess better. A wrong
/// guess costs one pass that runs on instead of stopping at its question.
pub(crate) struct LockHistory {
    exact: BTreeMap<PortalQuery, u32>,
    /// The latest answer to a question that starts unlocked, and locked.
    by_state: [Option<u32>; 2],
}

impl LockHistory {
    /// Answers kept before the history starts over.
    const LIMIT: usize = 1 << 16;

    pub(crate) const fn new() -> Self {
        Self {
            exact: BTreeMap::new(),
            by_state: [None; 2],
        }
    }

    fn record(&mut self, query: PortalQuery, answer: u32) {
        if self.exact.len() >= Self::LIMIT {
            self.exact.clear();
        }
        self.exact.insert(query, answer);
        self.by_state[usize::from(query.initially_locked)] = Some(answer);
    }
}

/// The answers already obtained, in the order requested. A repeated
/// request in a different portal cache is a distinct managed call.
///
/// A pass that meets a question without an answer goes on with a guess and
/// lists that question and every later one with the answer it assumed. The
/// pass is discarded. Its run up to the second listed question is the next
/// pass's run if the first answer equals its guess and the world is
/// unchanged, so that question is the one the next pass would ask, and so
/// on down the list. [`Self::answer`] therefore asks the managed handler
/// the same questions in the same order as one pass per question would.
#[derive(Default)]
pub(crate) struct PortalCalls {
    answers: Vec<(PortalQuery, Result<u32, Unsupported>)>,
    next: Cell<usize>,
    /// The questions after the last answer, with the answers assumed.
    guesses: RefCell<Vec<(PortalQuery, u32)>>,
    diverged: Cell<bool>,
    /// The pass stopped at its last guess instead of going on.
    stopped: Cell<bool>,
    disabled: RefCell<BTreeSet<u64>>,
    history: Option<&'static Mutex<LockHistory>>,
    /// What the passes read about objects and walls, while the state of the
    /// world that it depends on stays the same.
    #[cfg(native_stubs)]
    pub(super) learned: RefCell<super::world_candidate::Learned>,
    /// The plan of the last pass, until an answer differs from its guess.
    #[cfg(native_stubs)]
    guessed: RefCell<Option<Guessed>>,
    pub(crate) timestamp: u32,
}

/// A plan made with guesses, and what it left behind.
#[cfg(native_stubs)]
struct Guessed {
    plan: crate::saved_native_reader::GuessedPlan,
    disabled: BTreeSet<u64>,
    /// The count of reader acquisitions during its pass.
    writes: u64,
}

impl PortalCalls {
    pub(crate) fn new(timestamp: u32) -> Self {
        Self {
            timestamp,
            ..Self::default()
        }
    }

    /// Guesses also from the answers of earlier calls kept in `history`.
    pub(crate) fn with_history(mut self, history: &'static Mutex<LockHistory>) -> Self {
        self.history = Some(history);
        self
    }

    /// The managed answers obtained so far.
    #[cfg(test)]
    pub(crate) fn asked(&self) -> usize {
        self.answers.len()
    }

    /// The first question the last pass could not answer.
    pub(crate) fn pending(&self) -> Option<PortalQuery> {
        self.guesses.borrow().first().map(|&(query, _)| query)
    }

    /// Asks `ask` the pending question and, while each answer equals its
    /// guess and `unchanged` holds before the next call, the questions the
    /// pass asked after it. `unchanged` must tell whether the world the
    /// pass read is still the same.
    pub(crate) fn answer(
        &mut self,
        mut ask: impl FnMut(PortalQuery) -> Result<u32, Unsupported>,
        unchanged: impl Fn() -> bool,
    ) -> Batch {
        let guesses = std::mem::take(self.guesses.get_mut());
        let mut asked = 0;
        let mut end = BatchEnd::Done;
        for (query, guess) in guesses {
            if asked > 0 && !unchanged() {
                end = BatchEnd::Changed;
                break;
            }
            let answer = ask(query);
            if let (Ok(value), Some(history)) = (answer, self.history) {
                history
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .record(query, value);
            }
            self.answers.push((query, answer));
            asked += 1;
            if answer != Ok(guess) {
                end = BatchEnd::Mismatch;
                break;
            }
        }
        #[cfg(native_stubs)]
        if end != BatchEnd::Done {
            self.guessed.take();
        }
        self.next.set(0);
        self.stopped.set(false);
        self.disabled.get_mut().clear();
        Batch { asked, end }
    }

    pub(crate) fn finished(&self) -> bool {
        !self.diverged.get()
            && self.next.get() == self.answers.len()
            && self.guesses.borrow().is_empty()
    }

    /// Keeps the `plan` of a pass that ran to its end with guesses. The next
    /// pass would repeat it step by step if every answer equals its guess
    /// and the world stays the same. `writes` counts the acquisitions of the
    /// reader that may change it, up to and with the one of this pass.
    #[cfg(native_stubs)]
    pub(crate) fn keep(&self, plan: crate::saved_native_reader::GuessedPlan, writes: u64) {
        if self.stopped.get() || self.diverged.get() {
            return;
        }
        self.guessed.replace(Some(Guessed {
            plan,
            disabled: self.disabled.borrow().clone(),
            writes,
        }));
    }

    /// The kept plan, if the next pass, which holds the reader now, would
    /// only repeat it: every guess was right and nobody but this pass has
    /// acquired the reader since. The call is finished then.
    #[cfg(native_stubs)]
    pub(crate) fn confirmed(&self, writes: u64) -> Option<crate::saved_native_reader::GuessedPlan> {
        let kept = self.guessed.take()?;
        if self.pending().is_some() || writes != kept.writes.wrapping_add(1) {
            return None;
        }
        self.next.set(self.answers.len());
        self.disabled.replace(kept.disabled);
        Some(kept.plan)
    }

    /// The answers of this call from the first question on, for a repeat of
    /// a finished pass.
    pub(crate) fn again(&self) -> Self {
        Self {
            answers: self.answers.clone(),
            ..Self::new(self.timestamp)
        }
    }

    /// Why a pass that waits for no answer is still not finished.
    pub(crate) fn refusal(&self) -> &'static str {
        let consumed = &self.answers[..self.next.get()];
        if consumed.last().is_some_and(|(_, answer)| answer.is_err()) {
            "plan.portal-lock.callback"
        } else if self.diverged.get() {
            "plan.portal-lock.changed"
        } else {
            "plan.portal-lock.unasked"
        }
    }

    pub(crate) fn disabled(&mut self) -> impl Iterator<Item = u64> + '_ {
        self.disabled.get_mut().iter().copied()
    }

    pub(crate) fn query(&self, request: PortalQuery) -> Result<u32, Unsupported> {
        if self.diverged.get() {
            return Err(Unsupported);
        }
        let index = self.next.get();
        let Some(&(expected, answer)) = self.answers.get(index) else {
            if self.stopped.get() {
                return Err(Unsupported);
            }
            let guess = self.guess(request);
            self.guesses.borrow_mut().push((request, guess));
            if !(LOCKED..=DISCOURAGED).contains(&guess) {
                // An answer outside the states only disables the lot's
                // questions, so the pass would gain little by going on.
                self.stopped.set(true);
                return Err(Unsupported);
            }
            return Ok(guess);
        };
        if expected != request {
            // A change to the world while managed code ran invalidated the
            // traversal. Never apply another edge's answer.
            self.diverged.set(true);
            return Err(Unsupported);
        }
        self.next.set(index + 1);
        if answer.is_err() {
            self.diverged.set(true);
        }
        answer
    }

    /// The latest answer or guess for the same question in this call, else
    /// in the history, else the latest for a question with the same initial
    /// state in this call, else in the history, else that state. Any guess
    /// is exact; a good one saves a pass.
    fn guess(&self, request: PortalQuery) -> u32 {
        let guesses = self.guesses.borrow();
        let latest = |same: &dyn Fn(&PortalQuery) -> bool| {
            let guessed = guesses
                .iter()
                .rev()
                .map(|&(query, guess)| (query, Ok(guess)));
            guessed
                .chain(self.answers.iter().rev().copied())
                .find_map(|(query, answer)| answer.ok().filter(|_| same(&query)))
        };
        let history = self
            .history
            .map(|history| history.lock().unwrap_or_else(PoisonError::into_inner));
        latest(&|query| *query == request)
            .or_else(|| history.as_ref()?.exact.get(&request).copied())
            .or_else(|| latest(&|query| query.initially_locked == request.initially_locked))
            .or_else(|| history.as_ref()?.by_state[usize::from(request.initially_locked)])
            .unwrap_or(if request.initially_locked {
                LOCKED
            } else {
                UNLOCKED
            })
    }
}

impl SavedSearchWorld<'_> {
    pub(crate) fn portal_locked(
        &self,
        lot: u64,
        router: u64,
        owner: u64,
        from: u16,
        to: u16,
        initially_locked: bool,
    ) -> Result<u32, Unsupported> {
        let query = PortalQuery {
            lot,
            router,
            owner,
            from,
            to,
            initially_locked,
        };
        // An answered question leaves the stage alone: what fails after it
        // is a check of the search that asked.
        self.callbacks
            .ok_or(Unsupported)
            .and_then(|calls| calls.query(query))
            .inspect_err(|_| self.trace_stage("plan.portal-lock"))
    }

    pub(crate) fn portal_callbacks_disabled(&self, lot: u64) -> bool {
        self.callbacks
            .is_some_and(|calls| calls.disabled.borrow().contains(&lot))
    }

    pub(crate) fn disable_portal_callbacks(&self, lot: u64) {
        if let Some(calls) = self.callbacks {
            calls.disabled.borrow_mut().insert(lot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUERY: PortalQuery = PortalQuery {
        lot: 9,
        router: 11,
        owner: 15,
        from: 1,
        to: 2,
        initially_locked: true,
    };

    fn reverse() -> PortalQuery {
        PortalQuery {
            from: 2,
            to: 1,
            ..QUERY
        }
    }

    #[test]
    fn preserves_direction_sequence_and_duplicate_queries_across_passes() {
        let mut calls = PortalCalls::new(19);
        let asked = RefCell::new(Vec::new());
        let ask = |answer: u32| {
            let asked = &asked;
            move |query| {
                asked.borrow_mut().push(query);
                Ok(answer)
            }
        };
        // An initially locked portal is guessed locked; the pass goes on.
        assert_eq!(calls.query(QUERY), Ok(LOCKED));
        assert_eq!(calls.query(reverse()), Ok(LOCKED));
        assert_eq!(calls.pending(), Some(QUERY));
        assert!(!calls.finished());
        // A wrong guess ends the batch after its question.
        let wrong = Batch {
            asked: 1,
            end: BatchEnd::Mismatch,
        };
        assert_eq!(calls.answer(ask(2), || true), wrong);
        assert_eq!(calls.query(QUERY), Ok(2));
        // Now the other direction is guessed from the same initial state.
        assert_eq!(calls.query(reverse()), Ok(2));
        assert_eq!(calls.pending(), Some(reverse()));
        assert_eq!(calls.answer(ask(3), || true).asked, 1);
        assert_eq!(calls.query(QUERY), Ok(2));
        assert_eq!(calls.query(reverse()), Ok(3));
        // A repeated request is asked again, guessed from its last answer.
        assert_eq!(calls.query(QUERY), Ok(2));
        assert_eq!(calls.answer(ask(0), || true).asked, 1);
        assert_eq!(calls.query(QUERY), Ok(2));
        assert_eq!(calls.query(reverse()), Ok(3));
        assert_eq!(calls.query(QUERY), Ok(0));
        assert!(calls.finished());
        assert_eq!(calls.timestamp, 19);
        assert_eq!(asked.into_inner(), [QUERY, reverse(), QUERY]);
    }

    #[test]
    fn matching_guesses_are_asked_together_while_the_world_is_unchanged() {
        let other = PortalQuery {
            owner: 16,
            initially_locked: false,
            ..QUERY
        };
        for (unchanged, expected) in [(true, 3), (false, 1)] {
            let mut calls = PortalCalls::new(1);
            assert_eq!(calls.query(QUERY), Ok(LOCKED));
            assert_eq!(calls.query(other), Ok(UNLOCKED));
            assert_eq!(calls.query(reverse()), Ok(LOCKED));
            let mut asked = Vec::new();
            let batch = calls.answer(
                |query| {
                    asked.push(query);
                    Ok(if query.initially_locked {
                        LOCKED
                    } else {
                        UNLOCKED
                    })
                },
                || unchanged,
            );
            assert_eq!(batch.asked, expected);
            let end = if unchanged {
                BatchEnd::Done
            } else {
                BatchEnd::Changed
            };
            assert_eq!(batch.end, end);
            assert_eq!(asked, [QUERY, other, reverse()][..expected]);
            assert_eq!(calls.query(QUERY), Ok(LOCKED));
            if unchanged {
                assert_eq!(calls.query(other), Ok(UNLOCKED));
                assert_eq!(calls.query(reverse()), Ok(LOCKED));
                assert!(calls.finished());
            } else {
                assert!(calls.pending().is_none());
                assert_eq!(calls.query(other), Ok(UNLOCKED));
                assert_eq!(calls.pending(), Some(other));
            }
        }
    }

    #[test]
    fn later_calls_guess_from_the_answers_kept_in_the_history() {
        static HISTORY: Mutex<LockHistory> = Mutex::new(LockHistory::new());
        let other = PortalQuery { owner: 16, ..QUERY };
        let mut first = PortalCalls::new(1).with_history(&HISTORY);
        assert_eq!(first.query(QUERY), Ok(LOCKED));
        assert_eq!(first.answer(|_| Ok(0), || true).asked, 1);
        // A guess outside the states stops the pass as before.
        let mut second = PortalCalls::new(2).with_history(&HISTORY);
        assert_eq!(second.query(other), Err(Unsupported));
        assert_eq!(second.query(QUERY), Err(Unsupported));
        assert_eq!(second.pending(), Some(other));
        assert_eq!(second.answer(|_| Ok(2), || true).asked, 1);
        // A known question keeps its own answer, another one takes the
        // latest, unless this call already guessed one.
        let third = PortalCalls::new(3).with_history(&HISTORY);
        assert_eq!(third.query(reverse()), Ok(2));
        assert_eq!(third.query(QUERY), Err(Unsupported));
        assert_eq!(third.pending(), Some(reverse()));
        assert_eq!(PortalCalls::new(4).query(QUERY), Ok(LOCKED));
    }

    #[test]
    fn an_answer_the_pass_never_asked_for_is_told_apart() {
        let mut calls = PortalCalls::new(7);
        assert!(calls.query(QUERY).is_ok());
        assert_eq!(calls.answer(|_| Ok(1), || true).asked, 1);
        assert_eq!(calls.refusal(), "plan.portal-lock.unasked");
    }

    #[test]
    fn a_changed_request_or_callback_failure_never_opens_an_edge() {
        for (reply, next, refusal) in [
            (Err(Unsupported), QUERY, "plan.portal-lock.callback"),
            (
                Ok(2),
                PortalQuery { owner: 88, ..QUERY },
                "plan.portal-lock.changed",
            ),
        ] {
            let mut calls = PortalCalls::new(7);
            assert!(calls.query(QUERY).is_ok());
            assert_eq!(calls.answer(|_| reply, || true).asked, 1);
            assert_eq!(calls.query(next), Err(Unsupported));
            assert_eq!(calls.refusal(), refusal);
            assert_eq!(calls.pending(), None);
            assert!(!calls.finished());
            assert_eq!(calls.query(QUERY), Err(Unsupported));
        }
    }
}
