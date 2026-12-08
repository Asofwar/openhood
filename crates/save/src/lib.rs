//! Own versioned save format (serde + zstd).
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

use serde::{de::DeserializeOwned, Serialize};
use thiserror::Error;

const MAGIC: &[u8; 8] = b"OHSAVE\r\n";
const VERSION: u32 = 1;
const HEADER_BYTES: usize = 20;
const MAX_JSON_BYTES: usize = 16 * 1024 * 1024;
const MAX_FILE_BYTES: usize = MAX_JSON_BYTES + 128 * 1024;

/// An error reading, writing or decoding a save slot.
#[derive(Debug, Error)]
pub enum Error {
    #[error("unsupported save version {0}")]
    Version(u32),
    #[error("save exceeds a size limit")]
    Limit,
    #[error("invalid save header or frame length")]
    Invalid,
    #[error("save content is not valid for this version")]
    Json(#[from] serde_json::Error),
    #[error("save file or compressed frame could not be processed")]
    Io(#[from] io::Error),
}

/// Serializes a snapshot into a versioned, checksummed zstd frame.
pub fn encode<T: Serialize>(snapshot: &T) -> Result<Vec<u8>, Error> {
    let json = serde_json::to_vec(snapshot)?;
    if json.len() > MAX_JSON_BYTES {
        return Err(Error::Limit);
    }
    let mut compressor = zstd::bulk::Compressor::new(3)?;
    compressor.include_checksum(true)?;
    let compressed = compressor.compress(&json)?;
    if compressed.len() > MAX_FILE_BYTES - HEADER_BYTES {
        return Err(Error::Limit);
    }
    let mut bytes = Vec::with_capacity(HEADER_BYTES + compressed.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&VERSION.to_le_bytes());
    bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&compressed);
    Ok(bytes)
}

/// Verifies limits and reads a single frame into the requested snapshot type.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(Error::Limit);
    }
    let (header, frame) = bytes
        .split_first_chunk::<HEADER_BYTES>()
        .ok_or(Error::Invalid)?;
    if &header[..8] != MAGIC {
        return Err(Error::Invalid);
    }
    let word = |offset| {
        u32::from_le_bytes(
            header[offset..offset + 4]
                .try_into()
                .expect("known header field"),
        )
    };
    let version = word(8);
    if version != VERSION {
        return Err(Error::Version(version));
    }
    let raw_len = word(12) as usize;
    if raw_len > MAX_JSON_BYTES {
        return Err(Error::Limit);
    }
    if frame.len() != word(16) as usize
        || zstd::zstd_safe::find_frame_compressed_size(frame) != Ok(frame.len())
    {
        return Err(Error::Invalid);
    }
    let json = zstd::bulk::decompress(frame, raw_len)?;
    if json.len() != raw_len {
        return Err(Error::Invalid);
    }
    Ok(serde_json::from_slice(&json)?)
}

/// Reads a slot with an explicit limit even if the file changes size during the read.
pub fn read<T: DeserializeOwned>(path: &Path) -> Result<T, Error> {
    let mut data = Vec::new();
    File::open(path)?
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut data)?;
    decode(&data)
}

/// Writes the new snapshot beside the destination before atomically replacing the slot.
pub fn write<T: Serialize>(path: &Path, snapshot: &T) -> Result<(), Error> {
    let data = encode(snapshot)?;
    replace(path, |file| file.write_all(&data))?;
    Ok(())
}

fn replace(
    path: &Path,
    write_contents: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    write_contents(temporary.as_file_mut())?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_write_keeps_the_previous_slot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("household.ohs");
        write(&path, &42_u32).unwrap();
        let result = replace(&path, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("injected write failure"))
        });
        assert!(result.is_err());
        assert_eq!(read::<u32>(&path).unwrap(), 42);
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
