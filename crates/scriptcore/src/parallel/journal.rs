//! Ordered record of script-visible native events for differential runs.

use std::fmt;
use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize};

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

fn fnv(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// One event as scripts observed it: tick, event kind and a payload digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    /// Simulation tick at which the event became visible.
    pub tick: u64,
    /// Stable event name, for example `Route_Plan`.
    pub kind: String,
    /// FNV-1a 64 digest of the event payload bytes.
    pub digest: u64,
}

/// First position where two journals differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    /// Index of the first differing entry.
    pub index: usize,
    /// Entry of the left journal, absent when it ended first.
    pub left: Option<JournalEntry>,
    /// Entry of the right journal, absent when it ended first.
    pub right: Option<JournalEntry>,
}

impl fmt::Display for Divergence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "journals diverge at entry {}: {:?} vs {:?}",
            self.index, self.left, self.right
        )
    }
}

/// Append-only journal with a running digest.
///
/// Payloads are hashed, not stored, so the journal does not keep game data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventJournal {
    entries: Vec<JournalEntry>,
    digest: u64,
}

impl Default for EventJournal {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            digest: FNV_OFFSET,
        }
    }
}

impl EventJournal {
    /// Creates an empty journal.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends an event with its payload bytes.
    pub fn record(&mut self, tick: u64, kind: &str, payload: &[u8]) {
        let digest = fnv(FNV_OFFSET, payload);
        self.push(JournalEntry {
            tick,
            kind: kind.to_owned(),
            digest,
        });
    }

    fn push(&mut self, entry: JournalEntry) {
        self.digest = fnv(self.digest, &entry.tick.to_le_bytes());
        self.digest = fnv(self.digest, entry.kind.as_bytes());
        self.digest = fnv(self.digest, &[0]);
        self.digest = fnv(self.digest, &entry.digest.to_le_bytes());
        self.entries.push(entry);
    }

    /// Returns the recorded entries in order.
    pub fn entries(&self) -> &[JournalEntry] {
        &self.entries
    }

    /// Returns a digest of the whole event sequence.
    pub fn digest(&self) -> u64 {
        self.digest
    }

    /// Returns the first entry where `self` and `other` differ.
    pub fn first_divergence(&self, other: &Self) -> Option<Divergence> {
        let length = self.entries.len().max(other.entries.len());
        (0..length)
            .find(|&index| self.entries.get(index) != other.entries.get(index))
            .map(|index| Divergence {
                index,
                left: self.entries.get(index).cloned(),
                right: other.entries.get(index).cloned(),
            })
    }

    /// Writes one JSON object per line.
    pub fn write_jsonl(&self, mut output: impl Write) -> io::Result<()> {
        for entry in &self.entries {
            serde_json::to_writer(&mut output, entry)?;
            output.write_all(b"\n")?;
        }
        Ok(())
    }

    /// Reads a journal written by [`Self::write_jsonl`].
    pub fn read_jsonl(input: impl BufRead) -> io::Result<Self> {
        let mut journal = Self::new();
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            journal.push(serde_json::from_str(&line)?);
        }
        Ok(journal)
    }
}

#[cfg(test)]
mod tests {
    use super::EventJournal;

    #[test]
    fn divergence_reports_the_first_difference() {
        let mut left = EventJournal::new();
        let mut right = EventJournal::new();
        for journal in [&mut left, &mut right] {
            journal.record(1, "Route_Plan", b"path");
        }
        assert_eq!(left.digest(), right.digest());
        assert!(left.first_divergence(&right).is_none());
        left.record(2, "Query_GetObjectsInRange", b"[1,2]");
        right.record(2, "Query_GetObjectsInRange", b"[2,1]");
        let divergence = left.first_divergence(&right).unwrap();
        assert_eq!(divergence.index, 1);
        assert_ne!(left.digest(), right.digest());
        right.record(3, "Route_Plan", b"");
        assert_eq!(right.first_divergence(&left).unwrap().index, 1);
    }

    #[test]
    fn jsonl_round_trip_keeps_the_digest() {
        let mut journal = EventJournal::new();
        journal.record(5, "Thumbnail", &[1, 2, 3]);
        journal.record(6, "Route_Plan", &[]);
        let mut text = Vec::new();
        journal.write_jsonl(&mut text).unwrap();
        let read = EventJournal::read_jsonl(text.as_slice()).unwrap();
        assert_eq!(read, journal);
    }
}
