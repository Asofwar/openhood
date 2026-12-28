//! Which objects the latest steps of a revision counter concern.
//!
//! A cache keyed on a counter can keep what it derived from the other objects
//! when every step since names its object. A step nobody notes concerns
//! everything, so a forgotten note costs time and never a stale answer.

use std::collections::{HashMap, HashSet};

/// The latest step of each object. A town steps its counters thousands of
/// times in one simulation step, mostly for the few objects that move, so the
/// log is as long as the list of objects and not as the time since a question.
#[derive(Clone, Debug, Default)]
pub struct ChangeLog {
    latest: HashMap<u64, u64>,
    /// Every step after `start` up to `end` was noted.
    start: u64,
    end: u64,
    /// The object of the step `end`, whose entry in `latest` can be late.
    last: Option<u64>,
}

impl ChangeLog {
    /// The step that led to `revision` changed `object` and what hangs from
    /// it, or with `None` nothing an object's place or shape depends on.
    pub fn note(&mut self, revision: u64, object: Option<u64>) {
        let gapless = revision.checked_sub(1) == Some(self.end);
        if !gapless {
            self.latest.clear();
            self.last = None;
            self.start = revision.saturating_sub(1);
        }
        // Many steps in a row name the same object. Only the last of them counts.
        if let Some(last) = self.last.filter(|_| self.last != object) {
            self.latest.insert(last, self.end);
        }
        self.last = object;
        self.end = revision;
    }

    /// The objects named by the steps after `since` up to `now`. `None` when
    /// one of those steps was not noted.
    pub fn objects(&self, since: u64, now: u64) -> Option<HashSet<u64>> {
        if since == now {
            return Some(HashSet::new());
        }
        if now != self.end || !(self.start..now).contains(&since) {
            return None;
        }
        let latest = self.latest.iter();
        let named = latest.filter(|(_, &revision)| revision > since);
        Some(named.map(|(&object, _)| object).chain(self.last).collect())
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
    fn a_reader_far_behind_gets_the_objects_that_moved_since() {
        let mut log = ChangeLog::default();
        log.note(1, Some(90));
        // More steps than a town of four busy objects takes in a minute.
        for revision in 2..=100_000 {
            log.note(revision, (revision % 5 != 0).then_some(revision % 5));
        }
        let busy = HashSet::from([1, 2, 3, 4]);
        assert_eq!(log.objects(1, 100_000), Some(busy.clone()));
        assert_eq!(log.objects(0, 100_000), Some(&busy | &HashSet::from([90])));
        assert_eq!(log.objects(99_998, 100_000), Some(HashSet::from([4])));
        assert_eq!(log.latest.len(), 5);
    }

    /// The log answers as a list of all steps would.
    #[test]
    fn every_pair_of_steps_names_what_a_full_list_names() {
        let mut log = ChangeLog::default();
        let mut steps: Vec<Option<u64>> = Vec::new();
        for revision in 1..=60_u64 {
            let object = [None, Some(3), Some(3), Some(7), None, Some(1)];
            steps.push(object[(revision * revision % 11 % 6) as usize]);
            log.note(revision, steps[steps.len() - 1]);
            for since in 0..=revision {
                let listed = steps[since as usize..].iter().flatten().copied();
                assert_eq!(log.objects(since, revision), Some(listed.collect()));
            }
        }
    }
}
