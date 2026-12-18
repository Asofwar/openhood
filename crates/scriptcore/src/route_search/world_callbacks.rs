//! Managed portal queries for one route. No borrowed world may survive a
//! call to the managed event handler, which may in turn read the save.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
};

use super::{
    planner::portal_state::{LOCKED, UNLOCKED},
    world::SavedSearchWorld,
};
use crate::route_plan::Unsupported;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PortalQuery {
    pub(crate) lot: u64,
    pub(crate) router: u64,
    pub(crate) owner: u64,
    pub(crate) from: u16,
    pub(crate) to: u16,
    pub(crate) initially_locked: bool,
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
    disabled: RefCell<BTreeSet<u64>>,
    pub(crate) timestamp: u32,
}

impl PortalCalls {
    pub(crate) fn new(timestamp: u32) -> Self {
        Self {
            timestamp,
            ..Self::default()
        }
    }

    /// The first question the last pass could not answer.
    pub(crate) fn pending(&self) -> Option<PortalQuery> {
        self.guesses.borrow().first().map(|&(query, _)| query)
    }

    /// Asks `ask` the pending question and, while each answer equals its
    /// guess and `unchanged` holds before the next call, the questions the
    /// pass asked after it. `unchanged` must tell whether the world the
    /// pass read is still the same. Returns the number of questions asked.
    pub(crate) fn answer(
        &mut self,
        mut ask: impl FnMut(PortalQuery) -> Result<u32, Unsupported>,
        unchanged: impl Fn() -> bool,
    ) -> usize {
        let guesses = std::mem::take(self.guesses.get_mut());
        let mut asked = 0;
        for (query, guess) in guesses {
            if asked > 0 && !unchanged() {
                break;
            }
            let answer = ask(query);
            self.answers.push((query, answer));
            asked += 1;
            if answer != Ok(guess) {
                break;
            }
        }
        self.next.set(0);
        self.disabled.get_mut().clear();
        asked
    }

    pub(crate) fn finished(&self) -> bool {
        !self.diverged.get()
            && self.next.get() == self.answers.len()
            && self.guesses.borrow().is_empty()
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
            let guess = self.guess(request);
            self.guesses.borrow_mut().push((request, guess));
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

    /// The latest answer or guess for the same question, else the latest
    /// one for a question with the same initial state, else that state.
    /// Any guess is exact; a good one saves a pass.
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
        latest(&|query| *query == request)
            .or_else(|| latest(&|query| query.initially_locked == request.initially_locked))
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
        self.trace_stage("plan.portal-lock");
        self.callbacks.ok_or(Unsupported)?.query(PortalQuery {
            lot,
            router,
            owner,
            from,
            to,
            initially_locked,
        })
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
        assert_eq!(calls.answer(ask(2), || true), 1);
        assert_eq!(calls.query(QUERY), Ok(2));
        // Now the other direction is guessed from the same initial state.
        assert_eq!(calls.query(reverse()), Ok(2));
        assert_eq!(calls.pending(), Some(reverse()));
        assert_eq!(calls.answer(ask(3), || true), 1);
        assert_eq!(calls.query(QUERY), Ok(2));
        assert_eq!(calls.query(reverse()), Ok(3));
        // A repeated request is asked again, guessed from its last answer.
        assert_eq!(calls.query(QUERY), Ok(2));
        assert_eq!(calls.answer(ask(0), || true), 1);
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
            let count = calls.answer(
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
            assert_eq!(count, expected);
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
    fn a_changed_request_or_callback_failure_never_opens_an_edge() {
        for (reply, next) in [
            (Err(Unsupported), QUERY),
            (Ok(2), PortalQuery { owner: 88, ..QUERY }),
        ] {
            let mut calls = PortalCalls::new(7);
            assert!(calls.query(QUERY).is_ok());
            assert_eq!(calls.answer(|_| reply, || true), 1);
            assert_eq!(calls.query(next), Err(Unsupported));
            assert_eq!(calls.pending(), None);
            assert!(!calls.finished());
            assert_eq!(calls.query(QUERY), Err(Unsupported));
        }
    }
}
