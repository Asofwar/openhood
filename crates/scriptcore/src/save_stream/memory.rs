//! In-memory streams used by StreamHost. Source copying is a sequence of
//! 4 KiB reads and writes. The source cursor is never restored.

use super::{Streams, CLOSED, IO_ERROR, OUT_OF_RANGE, STREAMS};
use std::io::Cursor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Graph,
    Fixed,
    Growable,
}

pub(super) struct Stream {
    pub(super) cursor: Cursor<Vec<u8>>,
    pub(super) kind: Kind,
}

impl Streams {
    pub(super) fn insert(&mut self, bytes: Vec<u8>, kind: Kind) -> Result<u32, i32> {
        i32::try_from(bytes.len()).map_err(|_| OUT_OF_RANGE)?;
        if self.last_id >= 0x00ff_ffff {
            return Err(IO_ERROR);
        }
        self.last_id += 1;
        let id = 0x6000_0000 | self.last_id;
        self.handles.insert(
            id,
            Stream {
                cursor: Cursor::new(bytes),
                kind,
            },
        );
        Ok(id)
    }

    fn stream(&mut self, id: u32) -> Result<&mut Stream, i32> {
        self.handles.get_mut(&id).ok_or(CLOSED)
    }
}

impl Stream {
    pub(super) fn seek(&mut self, offset: i32, origin: i32) -> Result<i32, i32> {
        let length = self.cursor.get_ref().len() as i64;
        let base = match origin {
            0 => 0,
            1 => self.cursor.position() as i64,
            2 => length,
            _ => return Err(OUT_OF_RANGE),
        };
        let target = base + i64::from(offset);
        if !(0..=length).contains(&target) {
            match self.kind {
                Kind::Graph => return Err(OUT_OF_RANGE),
                Kind::Fixed => {
                    self.cursor.set_position(length as u64);
                    return Err(IO_ERROR);
                }
                Kind::Growable => {
                    let end = i32::try_from(target)
                        .ok()
                        .filter(|&n| n >= 0)
                        .ok_or(IO_ERROR)?;
                    // Reserving space alone does not extend the visible stream.
                    self.reserve(end as usize)?;
                }
            }
        }
        self.cursor.set_position(target as u64);
        Ok(target as i32)
    }

    fn reserve(&mut self, end: usize) -> Result<(), i32> {
        if end > i32::MAX as usize {
            return Err(IO_ERROR);
        }
        let bytes = self.cursor.get_mut();
        if bytes.capacity() < end {
            let next = (bytes.capacity() + bytes.capacity() / 2)
                .min(i32::MAX as usize)
                .max(end);
            bytes
                .try_reserve_exact(next - bytes.len())
                .map_err(|_| IO_ERROR)?;
        }
        Ok(())
    }

    fn read(&mut self, target: &mut [u8]) -> usize {
        let start = self.cursor.position() as usize;
        let bytes = self.cursor.get_ref();
        let count = target.len().min(bytes.len().saturating_sub(start));
        if count != 0 {
            target[..count].copy_from_slice(&bytes[start..start + count]);
            self.cursor.set_position((start + count) as u64);
        }
        count
    }

    fn write(&mut self, source: &[u8]) -> Result<(), i32> {
        if source.is_empty() {
            return Ok(());
        }
        let start = self.cursor.position() as usize;
        let end = start.checked_add(source.len()).ok_or(IO_ERROR)?;
        let limit = match self.kind {
            Kind::Graph => return Err(IO_ERROR),
            Kind::Fixed => end.min(self.cursor.get_ref().len()),
            Kind::Growable => {
                self.reserve(end)?;
                if self.cursor.get_ref().len() < end {
                    // A forward seek may leave a gap. Do not expose allocator contents.
                    self.cursor.get_mut().resize(end, 0);
                }
                end
            }
        };
        self.cursor.get_mut()[start..limit].copy_from_slice(&source[..limit - start]);
        self.cursor.set_position(limit as u64);
        if limit == end {
            Ok(())
        } else {
            Err(IO_ERROR)
        }
    }
}

pub(crate) fn create(initial: Option<&[u8]>) -> u32 {
    let (source, kind) = match initial {
        Some(bytes) => (bytes, Kind::Fixed),
        None => (&[][..], Kind::Growable),
    };
    let mut copy = Vec::new();
    if source.len() > i32::MAX as usize || copy.try_reserve_exact(source.len()).is_err() {
        return 0;
    }
    copy.extend_from_slice(source);
    STREAMS
        .lock()
        .ok()
        .and_then(|mut streams| streams.insert(copy, kind).ok())
        .unwrap_or(0)
}

pub(crate) fn read(id: u32, out: &mut [u8]) -> Result<usize, i32> {
    Ok(STREAMS.lock().map_err(|_| IO_ERROR)?.stream(id)?.read(out))
}

pub(crate) fn write(id: u32, input: &[u8]) -> i32 {
    let result = STREAMS
        .lock()
        .map_err(|_| IO_ERROR)
        .and_then(|mut streams| streams.stream(id)?.write(input));
    result.err().unwrap_or(0)
}

pub(crate) fn write_int(id: u32, value: i32, width: i32) -> i32 {
    if !(0..=4).contains(&width) {
        return super::size(id).err().unwrap_or(OUT_OF_RANGE);
    }
    write(id, &value.to_le_bytes()[..width as usize])
}

/// The CLR decimal arranges flags, high, low, middle. The file stores
/// the three magnitude words least significant first, followed by flags.
fn decimal_order(input: [u8; 16], indices: [usize; 4]) -> [u8; 16] {
    std::array::from_fn(|i| input[indices[i / 4] * 4 + i % 4])
}

pub(crate) fn write_decimal(id: u32, value: [u8; 16]) -> i32 {
    write(id, &decimal_order(value, [2, 3, 1, 0]))
}

pub(crate) fn read_decimal(id: u32) -> Result<[u8; 16], i32> {
    let mut bytes = [0; 16];
    if read(id, &mut bytes)? != bytes.len() {
        return Err(super::EOF);
    }
    Ok(decimal_order(bytes, [3, 2, 0, 1]))
}

fn transfer(streams: &mut Streams, destination: u32, source: u32) -> Result<(), i32> {
    streams.stream(destination)?;
    let src = streams.stream(source)?;
    let mut remaining = src.cursor.get_ref().len();
    src.seek(0, 0)?;
    let mut buffer = [0u8; 4096];
    while remaining != 0 {
        let n = remaining.min(buffer.len());
        if streams.stream(source)?.read(&mut buffer[..n]) != n {
            return Err(IO_ERROR);
        }
        streams.stream(destination)?.write(&buffer[..n])?;
        remaining -= n;
    }
    Ok(())
}

pub(crate) fn copy(destination: u32, source: u32) -> i32 {
    STREAMS
        .lock()
        .map_err(|_| IO_ERROR)
        .and_then(|mut streams| transfer(&mut streams, destination, source))
        .err()
        .unwrap_or(0)
}

pub(crate) fn to_array(id: u32) -> Result<Vec<u8>, i32> {
    let mut streams = STREAMS.lock().map_err(|_| IO_ERROR)?;
    let src = streams.stream(id)?;
    src.seek(0, 0)?;
    let n = src.cursor.get_ref().len();
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(n).map_err(|_| IO_ERROR)?;
    bytes.extend_from_slice(src.cursor.get_ref());
    src.cursor.set_position(n as u64);
    Ok(bytes)
}

#[cfg(test)]
mod tests;
