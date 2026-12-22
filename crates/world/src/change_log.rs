//! Which objects the latest steps of a revision counter concern.
//!
//! A cache keyed on a counter can keep what it derived from the other objects
//! when every step since names its object. A step nobody notes concerns
//! everything, so a forgotten note costs time and never a stale answer.

use std::collections::{HashSet, VecDeque};

/// Steps kept. A reader further behind starts afresh.
const KEPT: usize = 4096;

#[derive(Clone, Debug, Default)]
pub struct ChangeLog(VecDeque<(u64, Option<u64>)>);

impl ChangeLog {
    /// The step that led to `revision` changed `object` and what hangs from
    /// it, or with `None` nothing an object's place or shape depends on.
    pub fn note(&mut self, revision: u64, object: Option<u64>) {
        if self.0.len() == KEPT {
            self.0.pop_front();
        }
        self.0.push_back((revision, object));
    }

    /// The objects named by the steps after `since` up to `now`. `None` when
    /// one of those steps was not noted or is no longer kept.
    pub fn objects(&self, since: u64, now: u64) -> Option<HashSet<u64>> {
        let steps = usize::try_from(now.wrapping_sub(since)).ok()?;
        let first = self.0.len().checked_sub(steps)?;
        let mut expected = since;
        let mut objects = HashSet::new();
        for &(revision, object) in self.0.range(first..) {
            expected = expected.wrapping_add(1);
            if revision != expected {
                return None;
            }
            objects.extend(object);
        }
        Some(objects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_gapless_run_of_noted_steps_names_the_objects() {
        let mut log = ChangeLog::default();
        assert_eq!(log.objects(7, 7), Some(HashSet::new()));
        assert_eq!(log.objects(7, 8), None);
        log.note(8, Some(1));
        log.note(9, None);
        log.note(10, Some(1));
        log.note(11, Some(2));
        assert_eq!(log.objects(7, 11), Some(HashSet::from([1, 2])));
        assert_eq!(log.objects(8, 9), None);
        assert_eq!(log.objects(10, 11), Some(HashSet::from([2])));
        // Step 12 was not noted, neither as the last one nor in between.
        assert_eq!(log.objects(10, 12), None);
        log.note(13, Some(3));
        assert_eq!(log.objects(10, 13), None);
        assert_eq!(log.objects(12, 13), Some(HashSet::from([3])));
        // A counter that stepped back shares no step with the log.
        assert_eq!(log.objects(14, 13), None);
    }

    #[test]
    fn a_reader_too_far_behind_starts_afresh() {
        let mut log = ChangeLog::default();
        for revision in 1..=KEPT as u64 + 1 {
            log.note(revision, Some(revision));
        }
        assert_eq!(log.objects(0, KEPT as u64 + 1), None);
        let kept = log.objects(1, KEPT as u64 + 1).unwrap();
        assert_eq!(kept.len(), KEPT);
    }
}
