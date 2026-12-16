//! Scoped save graph reader and managed memory streams.

pub(crate) mod memory;
pub(crate) mod utf8;

use memory::{Kind, Stream};
use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Mutex, PoisonError};

pub(crate) const EOF: i32 = -1;
pub(crate) const CLOSED: i32 = -2;
pub(crate) const IO_ERROR: i32 = -3;
pub(crate) const INVALID_DATA: i32 = -4;
pub(crate) const OUT_OF_RANGE: i32 = -7;

const MAX_UTF8_BYTES: usize = 0x10000;

struct Streams {
    #[cfg(native_stubs)]
    output: Option<(u32, Option<Vec<u8>>)>,
    last_id: u32,
    graph: Option<u32>,
    handles: BTreeMap<u32, Stream>,
}

static STREAMS: Mutex<Streams> = Mutex::new(Streams {
    #[cfg(native_stubs)]
    output: None,
    last_id: 0,
    graph: None,
    handles: BTreeMap::new(),
});

/// Owns a temporary stream handle and closes it even if the reader returns early.
pub(crate) struct SaveStream {
    id: u32,
}

impl SaveStream {
    /// Makes owned graph bytes available to a reader at position zero.
    pub(crate) fn open(bytes: Vec<u8>) -> Result<Self, i32> {
        let mut streams = STREAMS.lock().map_err(|_| IO_ERROR)?;
        if streams.graph.is_some() {
            return Err(IO_ERROR);
        }
        let id = streams.insert(bytes, Kind::Graph)?;
        streams.graph = Some(id);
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
    let stream = streams.handles.get_mut(&id).ok_or(CLOSED)?;
    read(&mut stream.cursor)
}

/// Closes the indicated stream without affecting any newer handle.
pub(crate) fn close(id: u32) {
    let mut streams = STREAMS.lock().unwrap_or_else(PoisonError::into_inner);
    if streams.graph == Some(id) {
        streams.graph = None;
    }
    let _stream = streams.handles.remove(&id);
    #[cfg(native_stubs)]
    if let (Some(stream), Some((owner, bytes))) = (_stream, streams.output.as_mut()) {
        if *owner == id {
            *bytes = Some(stream.cursor.into_inner());
        }
    }
}

/// EndSaveObjects disposes the stream before returning to its caller.
/// Keep only this writer's closed bytes until its native owner takes them.
#[cfg(native_stubs)]
pub(crate) struct GraphOutput(u32);

#[cfg(native_stubs)]
impl GraphOutput {
    pub(crate) fn create() -> Option<Self> {
        let mut streams = STREAMS.lock().ok()?;
        if streams.output.is_some() {
            return None;
        }
        let id = streams.insert(Vec::new(), Kind::Growable).ok()?;
        streams.output = Some((id, None));
        Some(Self(id))
    }

    pub(crate) fn id(&self) -> u32 {
        self.0
    }

    pub(crate) fn finish(self) -> Option<Vec<u8>> {
        close(self.0);
        let mut streams = STREAMS.lock().ok()?;
        streams
            .output
            .as_mut()
            .filter(|(id, _)| *id == self.0)?
            .1
            .take()
    }
}

#[cfg(native_stubs)]
impl Drop for GraphOutput {
    fn drop(&mut self) {
        let mut streams = STREAMS.lock().unwrap_or_else(PoisonError::into_inner);
        streams.handles.remove(&self.0);
        if streams.output.as_ref().is_some_and(|(id, _)| *id == self.0) {
            streams.output = None;
        }
    }
}

/// Reads a fixed-width value as its serialized bytes.
pub(crate) fn read_exact<const N: usize>(id: u32) -> Result<[u8; N], i32> {
    let mut output = [0; N];
    read_into(id, &mut output)?;
    Ok(output)
}

/// A short read consumes the available bytes, then reports end of stream.
pub(crate) fn read_into(id: u32, output: &mut [u8]) -> Result<(), i32> {
    if memory::read(id, output)? == output.len() {
        Ok(())
    } else {
        Err(EOF)
    }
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
    STREAMS
        .lock()
        .map_err(|_| IO_ERROR)?
        .handles
        .get_mut(&id)
        .ok_or(CLOSED)?
        .seek(offset, origin)
}

#[cfg(test)]
mod tests {
    use std::panic::catch_unwind;

    use super::*;

    #[cfg(native_stubs)]
    #[test]
    fn object_writer_retains_only_its_own_closed_stream() {
        let stream = GraphOutput::create().unwrap();
        let id = stream.id();
        assert!(GraphOutput::create().is_none());
        assert_eq!(memory::write(id, b"managed"), 0);
        close(id);
        assert_eq!(size(id), Err(CLOSED));
        close(id);
        assert_eq!(stream.finish().unwrap(), b"managed");
        let cancelled = GraphOutput::create().unwrap();
        let id = cancelled.id();
        drop(cancelled);
        assert_eq!(size(id), Err(CLOSED));
        assert!(GraphOutput::create().is_some());
    }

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
        assert_eq!(output, [4, 0xaa]);
        assert_eq!(position(id), Ok(4));
        assert_eq!(seek(id, -1, 1), Ok(3));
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
        assert_eq!(
            utf8::read_text(text_id),
            Ok(Some(vec![u16::from(b'x'); 128]))
        );
        assert_eq!(utf8::read_text(text_id), Ok(Some(vec![97, 0, 98])));
        let mut word = [0];
        assert_eq!(utf8::read_chars(text_id, &mut word), Ok(1));
        assert_eq!(word, [0x20ac]);
        assert_eq!(utf8::read_one(text_id), Err(EOF));
        assert_eq!(position(text_id), Ok(138));
        drop(text);

        for bytes in [vec![0x80, 0x80, 0x80, 0x80, 0x08], vec![1, 0xff]] {
            let length = bytes.len() as i32;
            let invalid = SaveStream::open(bytes)?;
            assert_eq!(utf8::read_text(invalid.id()), Err(INVALID_DATA));
            assert_eq!(position(invalid.id()), Ok(length));
        }
        let missing = SaveStream::open(vec![2, b'a'])?;
        assert_eq!(utf8::read_text(missing.id()), Err(EOF));
        assert_eq!(position(missing.id()), Ok(2));
        drop(missing);

        let supplementary = SaveStream::open("😀".as_bytes().to_owned())?;
        assert_eq!(utf8::read_one(supplementary.id()), Err(EOF));
        assert_eq!(position(supplementary.id()), Ok(4));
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
