//! View cycles are local profile data. They do not confer ownership.
use std::collections::BTreeMap;

use anyhow::{ensure, Result};
use oh_dbpf::{Package, PackageWriter, Tgi};

const TRACKING: Tgi = Tgi {
    type_id: 0x0c07_469f,
    group: 0,
    instance: 0x13e4_0055_107f_0770,
};

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct Views(BTreeMap<u64, [u32; 2]>);

impl Views {
    pub(super) fn cycles(&self, id: u64) -> u32 {
        self.0.get(&id).map_or(0, |row| row[1])
    }

    pub(super) fn increment(&mut self, id: u64, threshold: u32) {
        let [count, cycles] = self.0.entry(id).or_default();
        *count = count.wrapping_add(1);
        if *count >= threshold {
            *count = 0;
            *cycles = cycles.wrapping_add(1);
        }
    }

    fn from_record(data: &[u8]) -> Option<Self> {
        let (header, rows) = data.split_at_checked(8)?;
        let version = u32::from_le_bytes(header[..4].try_into().ok()?);
        let n = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
        if version != 2 || n.checked_mul(16)? != rows.len() {
            return None;
        }
        let mut result = Self::default();
        for row in rows.chunks_exact(16) {
            let count = u32::from_le_bytes(row[..4].try_into().ok()?);
            let cycles = u32::from_le_bytes(row[4..8].try_into().ok()?);
            let id = u64::from_le_bytes(row[8..].try_into().ok()?);
            if result.0.insert(id, [count, cycles]).is_some() {
                return None;
            }
        }
        Some(result)
    }

    pub(crate) fn read(db: &Package) -> Option<Self> {
        let [entry] = db.entries() else { return None };
        if entry.tgi != TRACKING {
            return None;
        }
        Self::from_record(&db.read(entry).ok()?)
    }

    pub(crate) fn package(&self) -> Result<Vec<u8>> {
        let rows = self.0.iter().filter(|(_, counters)| **counters != [0, 0]);
        let n = u32::try_from(rows.clone().count())?;
        ensure!(n <= (u32::MAX - 8) / 16, "tracking record is too large");
        let mut data = 2u32.to_le_bytes().to_vec();
        data.extend(n.to_le_bytes());
        for (&id, &[count, cycles]) in rows {
            data.extend(count.to_le_bytes());
            data.extend(cycles.to_le_bytes());
            data.extend(id.to_le_bytes());
        }
        let mut db = PackageWriter::new();
        db.add(TRACKING, &data, true)?;
        Ok(db.finish()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn cycles_and_partial_views_round_trip_without_empty_rows() -> Result<()> {
        let mut views = Views::default();
        views.increment(0x1_0000_0021, 2);
        views.increment(0x1_0000_0021, 2);
        views.increment(7, 2);
        views.0.insert(8, [0, 0]);
        let saved = Package::from_bytes(views.package()?)?;
        let restored = Views::read(&saved).unwrap();
        assert_eq!(restored.0.len(), 2);
        assert_eq!(restored.0[&7], [1, 0]);
        assert_eq!(restored.cycles(0x1_0000_0021), 1);
        Ok(())
    }

    #[test]
    fn unknown_version_truncation_and_duplicate_ids_are_not_overwritten() {
        let mut record = [2u32, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        record.extend([0; 31]);
        assert!(Views::from_record(&record).is_none());
        record.push(0);
        assert!(Views::from_record(&record).is_none());
        record[16] = 1;
        assert!(Views::from_record(&record).is_some());
        record[0] = 3;
        assert!(Views::from_record(&record).is_none());
    }

    proptest! {
        #[test]
        fn arbitrary_tracking_records_have_bounded_reads(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
            let _ = Views::from_record(&bytes);
        }
    }
}
