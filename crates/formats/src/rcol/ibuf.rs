use super::{reader::Reader, Error};

/// A borrowed index stream.
#[derive(Debug)]
pub struct IndexBuffer<'a> {
    /// On-disk index flags.
    pub flags: u32,
    data: &'a [u8],
}

/// Parses an IBUF block header without allocating decoded indices.
pub fn parse(data: &[u8]) -> Result<IndexBuffer<'_>, Error> {
    let mut reader = Reader::tagged(data, b"IBUF", "IBUF")?;
    reader.skip(4)?;
    let flags = reader.word()?;
    reader.skip(4)?;
    Ok(IndexBuffer {
        flags,
        data: reader.remaining(),
    })
}

impl IndexBuffer<'_> {
    /// Decodes a section of the index stream. Deltas accumulate from the start.
    pub fn read(&self, start: usize, count: usize) -> Result<Vec<u32>, Error> {
        let wide = self.flags & 2 != 0;
        let delta = self.flags & 1 != 0;
        let size = if wide { 4 } else { 2 };
        let end = start
            .checked_add(count)
            .filter(|&end| end <= self.data.len() / size)
            .ok_or(Error::Truncated("IBUF range"))?;
        let from = if delta { 0 } else { start };
        let mut reader = Reader::new(&self.data[from * size..end * size], "IBUF elements");
        let mut result = Vec::new();
        result.try_reserve_exact(count)?;
        let mut last = 0u32;
        for index in from..end {
            let value = if wide {
                reader.word()?
            } else if delta {
                i32::from(i16::from_le_bytes(reader.array()?)) as u32
            } else {
                u32::from(u16::from_le_bytes(reader.array()?))
            };
            last = if delta {
                last.wrapping_add(value)
            } else {
                value
            };
            if index >= start {
                result.push(last);
            }
        }
        Ok(result)
    }
}
