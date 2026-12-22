//! Resolved audio events by name, with a bound on their decoded samples.
use crate::object_audio::{Deck, Source};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Decoded samples kept for events that may play again. Songs take tens of
/// MiB each, ordinary effects well under one.
const LIMIT: usize = 256 << 20;

struct Entry {
    /// `None` once the samples were dropped to stay within the limit.
    source: Option<Source>,
    /// The event's shuffled sample order, which outlives its samples.
    deck: Option<Arc<Mutex<Deck>>>,
    bytes: usize,
    used: u64,
}

/// Drops the least recently used samples over [`LIMIT`]. A voice that plays
/// keeps its own sample, and an event dropped here is resolved again.
pub(super) struct SoundSources {
    entries: HashMap<String, Entry>,
    bytes: usize,
    clock: u64,
    limit: usize,
}

impl Default for SoundSources {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            clock: 0,
            limit: LIMIT,
        }
    }
}

impl SoundSources {
    pub(super) fn get(&mut self, name: &str) -> Option<&Source> {
        self.clock += 1;
        let entry = self.entries.get_mut(name)?;
        entry.used = self.clock;
        entry.source.as_ref()
    }

    /// Keep the source under the name and return it, continuing the sample
    /// order the event had before its samples were dropped.
    pub(super) fn insert(&mut self, name: String, mut source: Source) -> Source {
        self.clock += 1;
        let (mut deck, mut bytes) = (None, 0);
        let old = self.entries.remove(&name);
        self.bytes -= old.as_ref().map_or(0, |entry| entry.bytes);
        if let Source::Resident(voice) = &mut source {
            if let Some(kept) = old.and_then(|entry| entry.deck) {
                voice.continue_deck(kept);
            }
            deck = Some(voice.deck());
            bytes = voice.bytes();
        }
        self.bytes += bytes;
        self.entries.insert(
            name,
            Entry {
                source: Some(source.clone()),
                deck,
                bytes,
                used: self.clock,
            },
        );
        while self.bytes > self.limit {
            let oldest = self
                .entries
                .values_mut()
                .filter(|entry| entry.bytes > 0 && entry.used < self.clock)
                .min_by_key(|entry| entry.used);
            let Some(entry) = oldest else {
                break;
            };
            self.bytes -= std::mem::take(&mut entry.bytes);
            entry.source = None;
        }
        source
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::{SoundSources, Source};
    use crate::object_audio::Resident;

    const LIMIT: usize = 1200;

    fn sources() -> SoundSources {
        SoundSources {
            limit: LIMIT,
            ..Default::default()
        }
    }

    fn sized(bytes: usize) -> Source {
        Source::Resident(Resident::sized(bytes, 3))
    }

    #[test]
    fn samples_over_the_limit_drop_the_least_recently_used_event() {
        let mut sources = sources();
        for name in ["first", "second"] {
            sources.insert(name.into(), sized(LIMIT / 2));
        }
        sources.insert("closed".into(), Source::Deleted);
        assert!(sources.get("first").is_some());
        sources.insert("third".into(), sized(LIMIT / 2));
        assert!(sources.get("second").is_none());
        for name in ["first", "third", "closed"] {
            assert!(sources.get(name).is_some());
        }
        // An event over the limit by itself is kept while it is the newest.
        sources.insert("huge".into(), sized(LIMIT + 12));
        assert!(sources.get("huge").is_some());
        assert!(sources.get("first").is_none() && sources.get("third").is_none());
        assert_eq!(sources.bytes, LIMIT + 12);
        sources.insert("small".into(), sized(12));
        assert!(sources.get("huge").is_none());
        assert_eq!(sources.bytes, 12);
    }

    #[test]
    fn a_dropped_event_continues_its_sample_order() {
        let mut sources = sources();
        let draws = |source: Source, count: usize| -> Vec<usize> {
            let Source::Resident(voice) = source else {
                panic!("a sized source has samples");
            };
            (0..count).map(|_| voice.draw()).collect()
        };
        let whole = draws(sized(12), 9);
        let mut split = draws(sources.insert("song".into(), sized(12)), 4);
        sources.insert("huge".into(), sized(LIMIT));
        assert!(sources.get("song").is_none());
        split.extend(draws(sources.insert("song".into(), sized(12)), 5));
        assert_eq!(split, whole);
    }
}
