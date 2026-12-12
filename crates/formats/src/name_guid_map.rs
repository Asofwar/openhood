use thiserror::Error;

/// DBPF resource type of a name GUID map.
pub const TYPE_ID: u32 = crate::types::NGMP;

/// Invalid NGMP table layout.
#[derive(Debug, Error)]
pub enum Error {
    #[error("truncated NGMP header")]
    TruncatedHeader,
    #[error("unsupported NGMP version {0}")]
    UnsupportedVersion(u32),
    #[error("NGMP declares {count} records but has {bytes} record bytes")]
    LengthMismatch { count: u32, bytes: usize },
}

/// Validates a version 1 NGMP table and yields its name hashes and GUIDs in file order.
pub fn parse(bytes: &[u8]) -> Result<impl Iterator<Item = (u64, u64)> + '_, Error> {
    let (version, rest) = bytes
        .split_first_chunk::<4>()
        .ok_or(Error::TruncatedHeader)?;
    let (count, rows) = rest
        .split_first_chunk::<4>()
        .ok_or(Error::TruncatedHeader)?;
    let version = u32::from_le_bytes(*version);
    if version != 1 {
        return Err(Error::UnsupportedVersion(version));
    }

    let count = u32::from_le_bytes(*count);
    let records = rows.chunks_exact(16);
    if !records.remainder().is_empty() || records.len() != count as usize {
        return Err(Error::LengthMismatch {
            count,
            bytes: rows.len(),
        });
    }
    Ok(records.map(|row| {
        let hash = u64::from_le_bytes(std::array::from_fn(|index| row[index]));
        let guid = u64::from_le_bytes(std::array::from_fn(|index| row[index + 8]));
        (hash, guid)
    }))
}
