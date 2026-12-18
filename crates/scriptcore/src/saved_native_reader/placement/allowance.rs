//! Managed overlap exceptions for placement tests.
//!
//! The original asks `HandToolAllowIntersection` in the middle of the area
//! checks. Managed code may query or edit the world, so OpenHood never calls
//! it while the reader lock is held. A test run records each question and
//! continues with an exact refusal for it. The caller then releases the lock,
//! asks managed code, and repeats the run with the answers known.

use crate::saved_native_reader::READERS;
use std::cell::RefCell;

type Matrix = [[f32; 4]; 4];
type Question = (u64, u64, Matrix);

#[derive(Default)]
struct Asked {
    answers: Vec<(Question, Option<bool>)>,
    pending: Vec<Question>,
}

thread_local! {
    static ASKED: RefCell<Option<Asked>> = const { RefCell::new(None) };
}

fn same(a: &Question, b: &Question) -> bool {
    a.0 == b.0
        && a.1 == b.1
        && a.2
            .iter()
            .flatten()
            .zip(b.2.iter().flatten())
            .all(|(x, y)| x.to_bits() == y.to_bits())
}

/// The managed answer for this pair and pose, when one is known. Without
/// a known answer the question is recorded for the caller of [`scope`].
/// `None` inside `Some` is a question that could not be answered.
pub(in crate::saved_native_reader) fn answer(
    first: u64,
    second: u64,
    matrix: Matrix,
) -> Option<bool> {
    ASKED.with(|asked| {
        let mut asked = asked.borrow_mut();
        let asked = asked.as_mut()?;
        let question = (first, second, matrix);
        if let Some((_, known)) = asked.answers.iter().find(|(q, _)| same(q, &question)) {
            return *known;
        }
        if !asked.pending.iter().any(|q| same(q, &question)) {
            asked.pending.push(question);
        }
        None
    })
}

/// Whether the last run left questions. The caller still holds the lock.
pub(in crate::saved_native_reader) fn waiting() -> bool {
    ASKED.with(|asked| {
        asked
            .borrow()
            .as_ref()
            .is_some_and(|a| !a.pending.is_empty())
    })
}

fn revision() -> Option<(u32, u64)> {
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    Some((reader.handle, reader.query_revision))
}

/// Asks managed code every recorded question. Must be called without the
/// reader lock. Returns whether any question was asked. An answer given
/// while the saved world changed is not used.
pub(in crate::saved_native_reader) fn ask() -> bool {
    let pending = ASKED.with(|asked| {
        asked
            .borrow_mut()
            .as_mut()
            .map(|a| std::mem::take(&mut a.pending))
            .unwrap_or_default()
    });
    if pending.is_empty() {
        return false;
    }
    for question in pending {
        let (first, second, matrix) = question;
        let before = revision();
        let allowed = crate::script_events::allows_intersection(first, second, &matrix);
        let known = (before.is_some() && revision() == before).then_some(allowed);
        ASKED.with(|asked| {
            if let Some(asked) = asked.borrow_mut().as_mut() {
                asked.answers.push((question, known));
            }
        });
    }
    true
}

/// Runs `body` with its own record of questions. A managed handler may
/// start a nested placement test, which gets a separate record.
pub(in crate::saved_native_reader) fn scope<T>(body: impl FnOnce() -> T) -> T {
    struct Restore(Option<Asked>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let outer = self.0.take();
            ASKED.with(|asked| *asked.borrow_mut() = outer);
        }
    }
    let _restore = Restore(ASKED.with(|asked| asked.replace(Some(Asked::default()))));
    body()
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: Matrix = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0.; 4],
    ];

    #[test]
    fn questions_are_recorded_only_inside_a_scope_and_asked_once() {
        assert_eq!(answer(1, 2, M), None);
        assert!(!waiting());
        scope(|| {
            assert_eq!(answer(1, 2, M), None);
            assert_eq!(answer(1, 2, M), None);
            assert!(waiting());
            scope(|| assert!(!waiting()));
            assert!(waiting());
            assert!(ask());
            assert!(!waiting());
            // An answered question, known or not, is not asked again.
            let _ = answer(1, 2, M);
            assert!(!waiting());
            assert!(!ask());
        });
        assert!(!waiting());
    }
}
