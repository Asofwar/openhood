//! Catalog deck foundation products (`316C78F2`) and the pool variant
//! used when importing older lots.
//!
//! See `docs/formats/catalog-foundation.md`.

use oh_dbpf::Tgi;
use thiserror::Error;

use crate::catalog_wall::FINISH_TYPE;

/// Resource type of catalog deck foundations.
pub const TYPE: u32 = 0x316C_78F2;

/// Foundation kind (`+0x88`) of a pool.
pub const POOL: u32 = 3;

/// Foundation kind (`+0x88`) of a fountain.
pub const FOUNTAIN: u32 = 5;

/// Failure to read a catalog foundation.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    /// The record ends before a required field.
    #[error("truncated catalog foundation")]
    Truncated,
    /// A version 2 or later record has no reference table.
    #[error("catalog foundation without a reference table")]
    NoReferences,
    /// Versions below 4 store the kind after the common product block.
    #[error("unsupported catalog foundation version {0}")]
    Version(u32),
}

/// Reads the foundation kind (`+0x88`): the word after the version and the
/// reference table header from version 4 on.
pub fn kind(bytes: &[u8]) -> Result<u32, Error> {
    let word = |index: usize| {
        bytes
            .get(index * 4..index * 4 + 4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
            .ok_or(Error::Truncated)
    };
    let version = word(0)?;
    if version < 4 {
        return Err(Error::Version(version));
    }
    if word(1)? == 0 {
        return Err(Error::NoReferences);
    }
    word(2)?;
    word(3)
}

/// Older lots use the first pool with variant zero. For a pool product
/// the variant is the final word before its table of resource references.
pub fn is_legacy_pool(bytes: &[u8]) -> Result<bool, Error> {
    if kind(bytes)? != POOL {
        return Ok(false);
    }
    let table = references(bytes)?.start;
    Ok(bytes[table - 4..table] == [0; 4])
}

/// Where the reference table with its count lies.
fn references(bytes: &[u8]) -> Result<std::ops::Range<usize>, Error> {
    let offset = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let size = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let table = offset.checked_add(8).ok_or(Error::Truncated)?;
    let end = table.checked_add(size).ok_or(Error::Truncated)?;
    if table < 20 || end > bytes.len() {
        return Err(Error::Truncated);
    }
    Ok(table..end)
}

/// The floor covering among the references of a foundation. A pool and a
/// fountain name the one of their bottom.
pub fn floor(bytes: &[u8]) -> Result<Option<Tgi>, Error> {
    kind(bytes)?;
    let table = &bytes[references(bytes)?];
    let rows = table.get(4..).ok_or(Error::Truncated)?.chunks_exact(16);
    let word = |row: &[u8], at: usize| u32::from_le_bytes(row[at..at + 4].try_into().unwrap());
    let mut keys = rows.map(|row| Tgi {
        type_id: word(row, 0),
        group: word(row, 4),
        instance: u64::from_le_bytes(row[8..].try_into().unwrap()),
    });
    Ok(keys.find(|key| key.type_id == FINISH_TYPE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    #[test]
    fn kind_follows_the_reference_table_header_from_version_four() {
        assert_eq!(kind(&record(&[4, 182, 52, 5, 12])), Ok(FOUNTAIN));
        assert_eq!(kind(&record(&[4, 0, 52, 5])), Err(Error::NoReferences));
        assert_eq!(kind(&record(&[2, 252, 52, 12])), Err(Error::Version(2)));
        assert_eq!(kind(&record(&[4, 182, 52])), Err(Error::Truncated));
    }

    #[test]
    fn the_floor_is_the_covering_among_the_references() {
        let wall = [crate::catalog_wall::TYPE, 0, 7, 0];
        let covering = [FINISH_TYPE, 0, 0x2030_A609, 0x2BDA];
        let head = [4, 20, 36, POOL, 8, 9, 0, 2];
        let pool = record(&[&head[..], &wall, &covering].concat());
        let key = Tgi {
            type_id: FINISH_TYPE,
            group: 0,
            instance: 0x2BDA_2030_A609,
        };
        assert_eq!(floor(&pool), Ok(Some(key)));
        assert_eq!(floor(&pool[..pool.len() - 1]), Err(Error::Truncated));
        let bare = record(&[&[4, 20, 20, POOL, 8, 9, 0, 1][..], &wall].concat());
        assert_eq!(floor(&bare), Ok(None));
    }

    #[test]
    fn only_the_default_pool_variant_moves_to_the_lower_storey() {
        let pool = record(&[4, 20, 4, 3, 8, 9, 0, 7]);
        assert_eq!(is_legacy_pool(&pool), Ok(true));
        assert_eq!(
            is_legacy_pool(&record(&[4, 20, 4, 3, 8, 9, 1, 0])),
            Ok(false)
        );
        assert_eq!(
            is_legacy_pool(&record(&[4, 20, 4, 2, 8, 9, 0, 7])),
            Ok(false)
        );
        assert_eq!(
            is_legacy_pool(&pool[..pool.len() - 1]),
            Err(Error::Truncated)
        );
        assert_eq!(
            is_legacy_pool(&record(&[4, 8, 4, 3, 0])),
            Err(Error::Truncated)
        );
    }
}
