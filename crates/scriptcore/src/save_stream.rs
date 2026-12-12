//! Scoped read-only byte stream for the persisted script graph.

use std::io::Cursor;
use std::str;
use std::sync::{Mutex, PoisonError};

pub(crate) const EOF: i32 = -1;
pub(crate) const CLOSED: i32 = -2;
pub(crate) const IO_ERROR: i32 = -3;
pub(crate) const INVALID_DATA: i32 = -4;
pub(crate) const OUT_OF_RANGE: i32 = -7;

const MAX_UTF8_BYTES: usize = 0x10000;

struct Streams {
    last_id: u32,
    active: Option<(u32, Cursor<Vec<u8>>)>,
}

static STREAMS: Mutex<Streams> = Mutex::new(Streams {
    last_id: 0,
    active: None,
});

/// Owns a temporary stream handle and closes it even if the reader returns early.
pub(crate) struct SaveStream {
    id: u32,
}

impl SaveStream {
    /// Makes owned graph bytes available to a reader at position zero.
    pub(crate) fn open(bytes: Vec<u8>) -> Result<Self, i32> {
        i32::try_from(bytes.len()).map_err(|_| OUT_OF_RANGE)?;
        let mut streams = STREAMS.lock().map_err(|_| IO_ERROR)?;
        if streams.active.is_some() {
            return Err(IO_ERROR);
        }
        let id = streams.last_id.checked_add(1).ok_or(IO_ERROR)?;
        streams.last_id = id;
        streams.active = Some((id, Cursor::new(bytes)));
        Ok(Self { id })
    }

    /// Returns the nonzero handle to pass to the managed reader.
    pub(crate) fn id(&self) -> u32 {
        self.id
    }
}

impl Drop for SaveStream {
    fn drop(&mut self) {
        close(self.id);
    }
}

fn with_cursor<T>(
    id: u32,
    read: impl FnOnce(&mut Cursor<Vec<u8>>) -> Result<T, i32>,
) -> Result<T, i32> {
    let mut streams = STREAMS.lock().map_err(|_| IO_ERROR)?;
    let (_, cursor) = streams
        .active
        .as_mut()
        .filter(|(active_id, _)| *active_id == id)
        .ok_or(CLOSED)?;
    read(cursor)
}

/// Closes the indicated stream without affecting any newer handle.
pub(crate) fn close(id: u32) {
    let mut streams = STREAMS.lock().unwrap_or_else(PoisonError::into_inner);
    if streams
        .active
        .as_ref()
        .is_some_and(|(active_id, _)| *active_id == id)
    {
        streams.active = None;
    }
}

/// Reads a fixed-width value as its serialized bytes.
pub(crate) fn read_exact<const N: usize>(id: u32) -> Result<[u8; N], i32> {
    let mut output = [0; N];
    read_into(id, &mut output)?;
    Ok(output)
}

/// Fills the destination and advances the cursor only if the entire span exists.
pub(crate) fn read_into(id: u32, output: &mut [u8]) -> Result<(), i32> {
    read_value(id, |remaining| {
        output.copy_from_slice(remaining.get(..output.len()).ok_or(EOF)?);
        Ok((output.len(), ()))
    })
}

/// Reads a UTF-8 string prefixed with its byte length in least-significant-first 7-bit groups.
pub(crate) fn read_utf8(id: u32) -> Result<String, i32> {
    read_value(id, |remaining| {
        let mut length = 0usize;
        for index in 0..5 {
            let byte = *remaining.get(index).ok_or(EOF)?;
            if index == 4 && byte > 7 {
                return Err(INVALID_DATA);
            }
            length |= usize::from(byte & 0x7f) << (index * 7);
            if byte < 0x80 {
                if length > MAX_UTF8_BYTES {
                    return Err(INVALID_DATA);
                }
                let prefix_size = index + 1;
                let end = prefix_size + length;
                let text = remaining.get(prefix_size..end).ok_or(EOF)?;
                let value = str::from_utf8(text).map_err(|_| INVALID_DATA)?.to_owned();
                return Ok((end, value));
            }
        }
        Err(INVALID_DATA)
    })
}

/// Reads an unprefixed UTF-8 scalar that fits in one UTF-16 code unit.
pub(crate) fn read_char_utf8(id: u32) -> Result<u16, i32> {
    read_value(id, |remaining| {
        let width = match *remaining.first().ok_or(EOF)? {
            0..=0x7f => 1,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            _ => return Err(INVALID_DATA),
        };
        let bytes = remaining.get(..width).ok_or(EOF)?;
        let text = str::from_utf8(bytes).map_err(|_| INVALID_DATA)?;
        let value = text.chars().next().ok_or(INVALID_DATA)?;
        Ok((width, value as u16))
    })
}

fn read_value<T>(id: u32, decode: impl FnOnce(&[u8]) -> Result<(usize, T), i32>) -> Result<T, i32> {
    with_cursor(id, |cursor| {
        let start = cursor.position() as usize;
        let (length, value) = decode(&cursor.get_ref()[start..])?;
        cursor.set_position((start + length) as u64);
        Ok(value)
    })
}

/// Returns the length of the active stream, in bytes.
pub(crate) fn size(id: u32) -> Result<i32, i32> {
    with_cursor(id, |cursor| Ok(cursor.get_ref().len() as i32))
}

/// Returns the active stream's current byte offset.
pub(crate) fn position(id: u32) -> Result<i32, i32> {
    with_cursor(id, |cursor| Ok(cursor.position() as i32))
}

/// Sets an offset relative to the beginning, current offset or end.
pub(crate) fn seek(id: u32, offset: i32, origin: i32) -> Result<i32, i32> {
    with_cursor(id, |cursor| {
        let len = cursor.get_ref().len() as i64;
        let base = match origin {
            0 => 0,
            1 => cursor.position() as i64,
            2 => len,
            _ => return Err(OUT_OF_RANGE),
        };
        let target = base + i64::from(offset);
        if !(0..=len).contains(&target) {
            return Err(OUT_OF_RANGE);
        }
        cursor.set_position(target as u64);
        Ok(target as i32)
    })
}

#[cfg(test)]
mod tests {
    use std::panic::catch_unwind;

    use super::*;

    #[test]
    fn reads_seeks_and_closes_only_the_current_stream() -> Result<(), i32> {
        let stream = SaveStream::open(vec![1, 2, 3, 4])?;
        let id = stream.id();
        assert_ne!(id, 0);
        assert_eq!(size(id), Ok(4));
        assert_eq!(position(id), Ok(0));
        assert_eq!(position(0), Err(CLOSED));
        assert!(SaveStream::open(vec![]).is_err());
        assert_eq!(read_exact::<2>(id), Ok([1, 2]));
        assert_eq!(seek(id, -1, 1), Ok(1));
        assert_eq!(seek(id, 0, 3), Err(OUT_OF_RANGE));
        assert_eq!(seek(id, -2, 1), Err(OUT_OF_RANGE));
        assert_eq!(seek(id, 5, 0), Err(OUT_OF_RANGE));
        assert_eq!(position(id), Ok(1));
        assert_eq!(seek(id, -1, 2), Ok(3));

        let mut output = [0xaa; 2];
        assert_eq!(read_into(id, &mut output), Err(EOF));
        assert_eq!(output, [0xaa; 2]);
        assert_eq!(position(id), Ok(3));
        assert_eq!(read_exact::<1>(id), Ok([4]));
        assert_eq!(read_exact::<1>(id), Err(EOF));
        assert_eq!(read_exact::<0>(id), Ok([]));
        close(id);
        assert_eq!(size(id), Err(CLOSED));

        let next = SaveStream::open(vec![5])?;
        let next_id = next.id();
        assert_ne!(id, next_id);
        drop(stream);
        assert_eq!(read_exact::<1>(next_id), Ok([5]));
        drop(next);
        assert_eq!(position(next_id), Err(CLOSED));

        let mut encoded = vec![0x80, 0x01];
        encoded.extend([b'x'; 128]);
        encoded.extend([3, b'a', 0, b'b', 0xe2, 0x82, 0xac, 0xe2]);
        let text = SaveStream::open(encoded)?;
        let text_id = text.id();
        assert_eq!(read_utf8(text_id), Ok("x".repeat(128)));
        assert_eq!(read_utf8(text_id), Ok("a\0b".to_owned()));
        assert_eq!(read_char_utf8(text_id), Ok(0x20ac));
        assert_eq!(read_char_utf8(text_id), Err(EOF));
        assert_eq!(position(text_id), Ok(137));
        drop(text);

        for bytes in [vec![0x80, 0x80, 0x80, 0x80, 0x08], vec![1, 0xff]] {
            let invalid = SaveStream::open(bytes)?;
            assert_eq!(read_utf8(invalid.id()), Err(INVALID_DATA));
            assert_eq!(position(invalid.id()), Ok(0));
        }
        let missing = SaveStream::open(vec![2, b'a'])?;
        assert_eq!(read_utf8(missing.id()), Err(EOF));
        assert_eq!(position(missing.id()), Ok(0));
        drop(missing);

        let supplementary = SaveStream::open("😀".as_bytes().to_owned())?;
        assert_eq!(read_char_utf8(supplementary.id()), Err(INVALID_DATA));
        assert_eq!(position(supplementary.id()), Ok(0));
        drop(supplementary);

        assert!(catch_unwind(|| {
            let _stream = SaveStream::open(vec![]).expect("open stream before unwinding");
            panic!("test unwind");
        })
        .is_err());
        let _reopened = SaveStream::open(vec![])?;
        Ok(())
    }
}
