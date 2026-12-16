use thiserror::Error;

use crate::{refpack, IndexEntry, Tgi, FILE_SIZE_MASK, HEADER_SIZE};

/// Failure to encode a DBPF 2.0 package.
#[derive(Debug, Error)]
pub enum PackageWriteError {
    /// The selected input stream could not be read.
    #[error("invalid source package: {0}")]
    Source(#[from] crate::DbpfError),
    /// An offset, length, or count exceeds its DBPF field width.
    #[error("size exceeds DBPF 2.0 limits")]
    SizeLimit,
    /// The encoder could not reserve enough memory.
    #[error("cannot allocate package buffer")]
    Allocation(#[from] std::collections::TryReserveError),
    /// A requested RefPack payload could not be encoded.
    #[error("cannot compress resource: {0}")]
    RefPack(#[from] refpack::RefPackError),
}

/// Builds a DBPF 2.0 package in memory in insertion order.
#[derive(Debug)]
pub struct PackageWriter {
    bytes: Vec<u8>,
    entries: Vec<IndexEntry>,
}

impl Default for PackageWriter {
    fn default() -> Self {
        Self {
            bytes: vec![0; HEADER_SIZE],
            entries: Vec::new(),
        }
    }
}

impl PackageWriter {
    /// Creates an empty package writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a resource, optionally encoding it as RefPack.
    ///
    /// On failure, the writer retains the resources already added.
    pub fn add(&mut self, tgi: Tgi, bytes: &[u8], compress: bool) -> Result<(), PackageWriteError> {
        let mem_size = u32::try_from(bytes.len()).map_err(|_| PackageWriteError::SizeLimit)?;
        let packed;
        let data = if compress {
            packed = refpack::compress(bytes)?;
            &packed
        } else {
            bytes
        };
        self.append(tgi, data, mem_size, compress)
    }

    /// Copy an entry from an immutable package snapshot without decompressing
    /// unchanged bodies. An edited resource takes precedence over its backing.
    pub fn copy_entry(
        &mut self,
        package: &crate::Package,
        index: usize,
    ) -> Result<(), PackageWriteError> {
        let entry = package
            .entries()
            .get(index)
            .ok_or(crate::DbpfError::OutOfBounds("copy index"))?;
        if let Some(bytes) = package.replacements.get(&(entry.offset, entry.tgi)) {
            return self.add(entry.tgi, bytes, false);
        }
        if !entry.has_stream() {
            return self.append(entry.tgi, &[0], u32::MAX, false);
        }
        self.append(
            entry.tgi,
            package.raw(entry)?,
            entry.mem_size,
            entry.compressed,
        )
    }

    fn append(
        &mut self,
        tgi: Tgi,
        data: &[u8],
        mem_size: u32,
        compress: bool,
    ) -> Result<(), PackageWriteError> {
        let file_size = u32::try_from(data.len()).map_err(|_| PackageWriteError::SizeLimit)?;
        let offset = u32::try_from(self.bytes.len()).map_err(|_| PackageWriteError::SizeLimit)?;
        if file_size > FILE_SIZE_MASK || offset.checked_add(file_size).is_none() {
            return Err(PackageWriteError::SizeLimit);
        }

        self.entries.try_reserve(1)?;
        self.bytes.try_reserve(data.len())?;
        self.bytes.extend_from_slice(data);
        self.entries.push(IndexEntry {
            tgi,
            offset,
            file_size,
            mem_size,
            compressed: compress,
        });
        Ok(())
    }

    /// Finalizes the header and index and returns the package bytes.
    pub fn finish(mut self) -> Result<Vec<u8>, PackageWriteError> {
        self.bytes[..4].copy_from_slice(b"DBPF");
        put_word(&mut self.bytes, 4, 2);
        put_word(&mut self.bytes, 60, 3);

        let Some(first) = self.entries.first() else {
            return Ok(self.bytes);
        };
        let shared_type = self
            .entries
            .iter()
            .all(|entry| entry.tgi.type_id == first.tgi.type_id);
        let shared_group = self
            .entries
            .iter()
            .all(|entry| entry.tgi.group == first.tgi.group);
        let flags = u32::from(shared_type) | (u32::from(shared_group) << 1);
        let shared_count = flags.count_ones();
        let count = u32::try_from(self.entries.len()).map_err(|_| PackageWriteError::SizeLimit)?;
        let offset = u32::try_from(self.bytes.len()).map_err(|_| PackageWriteError::SizeLimit)?;
        let index_size = count
            .checked_mul(32 - shared_count * 4)
            .and_then(|entries_size| entries_size.checked_add(4 + shared_count * 4))
            .filter(|size| offset.checked_add(*size).is_some())
            .ok_or(PackageWriteError::SizeLimit)?;
        self.bytes.try_reserve(index_size as usize)?;
        put_word(&mut self.bytes, 36, count);
        put_word(&mut self.bytes, 44, index_size);
        put_word(&mut self.bytes, 64, offset);

        append_word(&mut self.bytes, flags);
        if shared_type {
            append_word(&mut self.bytes, first.tgi.type_id);
        }
        if shared_group {
            append_word(&mut self.bytes, first.tgi.group);
        }
        for entry in self.entries {
            if !shared_type {
                append_word(&mut self.bytes, entry.tgi.type_id);
            }
            if !shared_group {
                append_word(&mut self.bytes, entry.tgi.group);
            }
            append_word(&mut self.bytes, (entry.tgi.instance >> 32) as u32);
            append_word(&mut self.bytes, entry.tgi.instance as u32);
            append_word(&mut self.bytes, entry.offset);
            append_word(&mut self.bytes, entry.file_size | !FILE_SIZE_MASK);
            append_word(&mut self.bytes, entry.mem_size);
            let compression = if entry.compressed { 0xffff } else { 0 };
            append_word(&mut self.bytes, 0x0001_0000 | compression);
        }
        Ok(self.bytes)
    }
}

fn put_word(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn append_word(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}
