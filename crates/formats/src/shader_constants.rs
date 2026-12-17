//! Read SPKG metadata as data. Keep the link table and block offsets, not
//! all the programs. A pass names one-based entries in the link table.
use crate::audio_tuning::name_hash;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::ops::Range;

fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..)?.get(..4)?.try_into().ok()?,
    ))
}

fn floats(bytes: &[u8]) -> Option<[f32; 4]> {
    let mut values = [0.; 4];
    for (i, v) in values.iter_mut().enumerate() {
        *v = f32::from_bits(word(bytes, 4 * i)?);
        if !v.is_finite() {
            return None;
        }
    }
    Some(values)
}

fn read<const N: usize>(reader: &mut impl Read) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    reader.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

struct Directory {
    programs: Vec<Range<u64>>,
    metadata: u64,
    data: u64,
    size: u64,
}

impl Directory {
    fn read<R: Read + Seek>(reader: &mut BufReader<R>) -> Option<Self> {
        let size = reader.seek(SeekFrom::End(0)).ok()?;
        reader.rewind().ok()?;
        let header = read::<24>(reader)?;
        if &header[..4] != b"SPKG"
            || word(&header, 4)? != 2
            || &header[8..12] != b"SHDB"
            || &header[16..20] != b"LINK"
        {
            return None;
        }
        let metadata = 16 + u64::from(word(&header, 12)?);
        let count = word(&header, 20)?;
        if metadata + 4 > size || metadata < 24 + 15 * u64::from(count) {
            return None;
        }
        let mut cursor = 24;
        let mut programs = Vec::new();
        for _ in 0..count {
            let len = u64::from(word(&read::<7>(reader)?, 3)?);
            let start = cursor + 7;
            cursor = start + len;
            if len < 8 || cursor > metadata {
                return None;
            }
            programs.push(start..cursor);
            reader.seek_relative(len as i64).ok()?;
        }
        reader.seek(SeekFrom::Start(metadata)).ok()?;
        if &read::<4>(reader)? != b"SMDB" {
            return None;
        }
        Some(Self {
            programs,
            metadata,
            data: cursor,
            size,
        })
    }
}

/// For parsers that already hold SPKG bytes. The second slice starts
/// with SMDB. Program slot n maps to element n-1 of the first result.
pub fn links(data: &[u8]) -> Option<(Vec<&[u8]>, &[u8])> {
    let directory = Directory::read(&mut BufReader::new(Cursor::new(data)))?;
    let programs = directory
        .programs
        .iter()
        .map(|r| data.get(usize::try_from(r.start).ok()?..usize::try_from(r.end).ok()?))
        .collect::<Option<_>>()?;
    Some((
        programs,
        data.get(usize::try_from(directory.metadata).ok()?..)?,
    ))
}

/// Float definitions in instruction order, each with its destination
/// register. Other instructions and comments are skipped by word count.
pub fn constants(program: &[u8]) -> Option<Vec<(u32, [f32; 4])>> {
    if !matches!(program.get(..4)?, b"PSHD" | b"VSHD")
        || word(program, 4)? as usize != program.len().checked_sub(8)?
    {
        return None;
    }
    let mut fields = Vec::new();
    let mut rest = program.get(12..)?;
    loop {
        let header = word(rest, 0)?;
        let code = header & 65535;
        if code == 65535 {
            return Some(fields);
        }
        let count = if code == 65534 {
            (header >> 16) & 32767
        } else {
            (header >> 24) & 15
        } as usize;
        let length = 4 * (count + 1);
        let instruction = rest.get(..length)?;
        if code == 81 {
            if count != 5 {
                return None;
            }
            fields.push((word(instruction, 4)? & 2047, floats(&instruction[8..])?));
        }
        rest = rest.get(length..)?;
    }
}

#[derive(Clone, Copy)]
pub struct Pass {
    vertex: u32,
    pixel: u32,
    defaults: Option<u32>,
}

struct Block {
    name: u32,
    id: u32,
    range: Range<u64>,
}

pub struct Library<R> {
    source: BufReader<R>,
    directory: Directory,
    blocks: Vec<Block>,
}

impl<R: Read + Seek> Library<R> {
    /// Open a seekable package. Skip unrelated block bodies and programs.
    pub fn open(mut source: BufReader<R>) -> Option<Self> {
        let directory = Directory::read(&mut source)?;
        let mut header = Vec::new();
        source
            .by_ref()
            .take(1024 * 1024)
            .read_to_end(&mut header)
            .ok()?;
        let start = header
            .windows(12)
            .position(|w| &w[..4] == b"SHDS" && &w[8..] == b"SBLK")?;
        let count = word(&header, start + 4)?;
        let mut cursor = directory.metadata + 4 + start as u64 + 8;
        if cursor + 16 * u64::from(count) > directory.size {
            return None;
        }
        source.seek(SeekFrom::Start(cursor)).ok()?;
        let mut blocks = Vec::new();
        for _ in 0..count {
            let block = read::<16>(&mut source)?;
            if &block[..4] != b"SBLK" {
                return None;
            }
            let len = u64::from(word(&block, 12)?);
            let start = cursor + 16;
            cursor = start + len;
            if cursor > directory.size {
                return None;
            }
            blocks.push(Block {
                name: word(&block, 4)?,
                id: word(&block, 8)?,
                range: start..cursor,
            });
            source.seek_relative(len as i64).ok()?;
        }
        Some(Self {
            source,
            directory,
            blocks,
        })
    }

    fn range(&mut self, range: Range<u64>) -> Option<Vec<u8>> {
        self.source.seek(SeekFrom::Start(range.start)).ok()?;
        let len = range.end.checked_sub(range.start)?;
        let mut data = Vec::new();
        self.source.by_ref().take(len).read_to_end(&mut data).ok()?;
        (data.len() as u64 == len).then_some(data)
    }

    /// Select the first pass of a named technique in one block variant.
    pub fn named(&mut self, block: &str, id: u32, technique: &str) -> Option<Pass> {
        self.find(block, Some(id), Some(technique))
    }

    /// Select a named technique or the block's first technique.
    pub fn find(&mut self, block: &str, id: Option<u32>, technique: Option<&str>) -> Option<Pass> {
        let name = name_hash(block);
        let hash = technique.map(name_hash);
        for index in 0..self.blocks.len() {
            let entry = &self.blocks[index];
            if entry.name != name || id.is_some_and(|v| v != entry.id) {
                continue;
            }
            let bytes = self.range(entry.range.clone())?;
            let Some(row) = bytes.windows(32).position(|r| {
                &r[..4] == b"TECH"
                    && &r[12..16] == b"PASS"
                    && word(r, 8) != Some(0)
                    && (hash.is_none() || hash == word(r, 4))
            }) else {
                continue;
            };
            let pass = &bytes[row..];
            return Some(Pass {
                vertex: word(pass, 24)?,
                pixel: word(pass, 28)?,
                defaults: (pass.get(32..36) == Some(b"PARM"))
                    .then(|| word(pass, 36))
                    .flatten(),
            });
        }
        None
    }

    fn definitions(&mut self, slot: u32, expected: &[u8; 4]) -> Option<Vec<(u32, [f32; 4])>> {
        let range = self
            .directory
            .programs
            .get(slot.checked_sub(1)? as usize)?
            .clone();
        let bytes = self.range(range)?;
        if !bytes.starts_with(expected) {
            return None;
        }
        constants(&bytes)
    }

    pub fn vertex(&mut self, pass: Pass) -> Option<Vec<(u32, [f32; 4])>> {
        self.definitions(pass.vertex, b"VSHD")
    }

    pub fn pixel(&mut self, pass: Pass) -> Option<Vec<(u32, [f32; 4])>> {
        self.definitions(pass.pixel, b"PSHD")
    }

    /// PARM offsets count 32-bit words in DBUF. Read only the requested
    /// float4 and refuse references outside this buffer.
    pub fn defaults(&mut self, pass: Pass, offset: u32) -> Option<[f32; 4]> {
        self.source
            .seek(SeekFrom::Start(self.directory.data))
            .ok()?;
        let head = read::<8>(&mut self.source)?;
        let word_index = u64::from(pass.defaults?) + u64::from(offset);
        let size = u64::from(word(&head, 4)?);
        if &head[..4] != b"DBUF"
            || word_index + 4 > size
            || self.directory.data + 8 + size * 4 > self.directory.metadata
        {
            return None;
        }
        self.source.seek_relative((word_index * 4) as i64).ok()?;
        floats(&read::<16>(&mut self.source)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_directory_rejects_out_of_range_programs() {
        let mut header = Vec::from(*b"SPKG");
        header.extend(2u32.to_le_bytes());
        header.extend(b"SHDB");
        header.extend(8u32.to_le_bytes());
        header.extend(b"LINK");
        header.extend(0u32.to_le_bytes());
        header.extend(b"SMDB");
        assert!(matches!(links(&header),Some((v,b"SMDB")) if v.is_empty()));
        header[20] = 1;
        assert!(links(&header).is_none());
    }
}
