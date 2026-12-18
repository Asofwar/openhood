//! Managed portal queries for one route. No borrowed world may survive a
//! call to the managed event handler, which may in turn read the save.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
};

use super::world::SavedSearchWorld;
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
#[derive(Default)]
pub(crate) struct PortalCalls {
    answers: Vec<(PortalQuery, Result<u32, Unsupported>)>,
    next: Cell<usize>,
    pending: Cell<Option<PortalQuery>>,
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

    pub(crate) fn pending(&self) -> Option<PortalQuery> {
        self.pending.get()
    }

    pub(crate) fn resume(&mut self, query: PortalQuery, answer: Result<u32, Unsupported>) {
        debug_assert_eq!(self.pending.get(), Some(query));
        self.pending.set(None);
        self.answers.push((query, answer));
        self.next.set(0);
        self.disabled.get_mut().clear();
    }

    pub(crate) fn finished(&self) -> bool {
        !self.diverged.get()
            && self.next.get() == self.answers.len()
            && self.pending.get().is_none()
    }

    pub(crate) fn disabled(&mut self) -> impl Iterator<Item = u64> + '_ {
        self.disabled.get_mut().iter().copied()
    }

    pub(crate) fn query(&self, request: PortalQuery) -> Result<u32, Unsupported> {
        if self.pending.get().is_some() || self.diverged.get() {
            return Err(Unsupported);
        }
        let index = self.next.get();
        let Some(&(expected, answer)) = self.answers.get(index) else {
            self.pending.set(Some(request));
            return Err(Unsupported);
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

    #[test]
    fn preserves_direction_sequence_and_duplicate_queries_across_resumes() {
        let mut calls = PortalCalls::new(19);
        let reverse = PortalQuery {
            from: 2,
            to: 1,
            ..QUERY
        };
        assert_eq!(calls.query(QUERY), Err(Unsupported));
        assert_eq!(calls.query(reverse), Err(Unsupported));
        assert_eq!(calls.pending(), Some(QUERY));
        calls.resume(QUERY, Ok(2));
        assert!(!calls.finished());
        assert_eq!(calls.query(QUERY), Ok(2));
        assert_eq!(calls.query(reverse), Err(Unsupported));
        calls.resume(reverse, Ok(3));
        assert_eq!(calls.query(QUERY), Ok(2));
        assert_eq!(calls.query(reverse), Ok(3));
        assert_eq!(calls.query(QUERY), Err(Unsupported));
        calls.resume(QUERY, Ok(0));
        assert_eq!(calls.query(QUERY), Ok(2));
        assert_eq!(calls.query(reverse), Ok(3));
        assert_eq!(calls.query(QUERY), Ok(0));
        assert!(calls.finished());
        assert_eq!(calls.timestamp, 19);
    }

    #[test]
    fn a_changed_request_or_callback_failure_never_opens_an_edge() {
        for (reply, next) in [
            (Err(Unsupported), QUERY),
            (Ok(2), PortalQuery { owner: 88, ..QUERY }),
        ] {
            let mut calls = PortalCalls::new(7);
            assert!(calls.query(QUERY).is_err());
            calls.resume(QUERY, reply);
            assert_eq!(calls.query(next), Err(Unsupported));
            assert_eq!(calls.pending(), None);
            assert!(!calls.finished());
            assert_eq!(calls.query(QUERY), Err(Unsupported));
        }
    }
}
