//! Record framing for persisted animation-controller state inside OBJN.

use super::{table, Error, Reader};

const MAX_CONTROLLER_DEPTH: u8 = 32;

/// Saved Animation component: the rig ordinal and every saved track slot.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct Component {
    pub(super) rig: u16,
    /// Track priority of each saved slot and whether its root controller is non-null.
    pub(super) tracks: Vec<(u32, bool)>,
}

pub(super) fn read_component(reader: &mut Reader<'_>) -> Result<Component, Error> {
    let rig = u16::from_le_bytes(reader.array()?);
    if reader.array::<1>()? == [0] {
        return Ok(Component {
            rig,
            tracks: Vec::new(),
        });
    }
    read_version(reader, 1, "lot animation controller table")?;
    let count = bounded_count(reader, 12)?;
    let mut tracks = Vec::with_capacity(count);
    for _ in 0..count {
        let priority = reader.word()?;
        tracks.push((priority, read_controller(reader, 0)?));
    }
    Ok(Component { rig, tracks })
}

/// Consumes one controller tree and reports whether its root is non-null.
fn read_controller(reader: &mut Reader<'_>, depth: u8) -> Result<bool, Error> {
    if depth >= MAX_CONTROLLER_DEPTH {
        return Err(Error::Invalid("lot animation controller nesting"));
    }
    read_version(reader, 1, "lot animation controller header")?;
    let controller = reader.word()?;
    if controller == 0 {
        return Ok(false);
    }
    read_version(reader, 1, "lot animation controller base")?;
    reader.skip(5)?;
    match controller {
        0x067c_5cab => {
            read_version(reader, 1, "lot animation controller list")?;
            reader.skip(12)?;
            for _ in 0..2 {
                read_controller_link(reader, depth + 1)?;
            }
            let count = bounded_count(reader, 24)?;
            for _ in 0..count {
                read_controller_link(reader, depth + 1)?;
            }
        }
        0xb489_fc2c => read_actor_controller(reader)?,
        0x0664_fb68 => {
            read_version(reader, 1, "lot animation leaf controller")?;
        }
        0x060c_aeef => {
            reader.skip(4)?;
            read_version(reader, 1, "lot animation leaf controller")?;
        }
        0x07a1_1ba8 => {
            read_version(reader, 1, "lot animation wrapped controller")?;
            read_controller(reader, depth + 1)?;
        }
        _ => return Err(Error::Invalid("unsupported lot animation controller")),
    }
    Ok(true)
}

fn read_controller_link(reader: &mut Reader<'_>, depth: u8) -> Result<(), Error> {
    read_controller(reader, depth)?;
    reader.skip(16)?;
    Ok(())
}

fn read_actor_controller(reader: &mut Reader<'_>) -> Result<(), Error> {
    let version = read_version(reader, 3, "lot animation actor controller")?;
    let flags = reader.word()?;
    reader.skip(32)?; // Two resource keys.
    reader.skip(4)?;
    let actor_count = reader.count()?;
    let has_actor_data = reader.word()? != 0;
    reader.skip(8)?;
    if has_actor_data {
        check_count(reader, actor_count, 4)?;
        for _ in 0..actor_count {
            table(reader, 20, "lot animation actor data")?;
        }
    }
    if flags & 1 != 0 {
        let count = bounded_count(reader, 8)?;
        for _ in 0..count {
            reader.skip(4)?; // Parameter key.
            if reader.word()? == 0 {
                continue;
            }
            reader.skip(16)?;
            if reader.word()? != 0 {
                reader.skip(8)?;
                if reader.word()? != 0 {
                    reader.skip(4)?;
                }
                reader.skip(66)?;
            }
        }
    }
    let tail = [0, 18, 27, 28][version as usize];
    reader.skip(tail)?;
    Ok(())
}

fn read_version(reader: &mut Reader<'_>, maximum: u32, kind: &'static str) -> Result<u32, Error> {
    let version = reader.word()?;
    if version > maximum {
        return Err(Error::Version { kind, version });
    }
    Ok(version)
}

fn bounded_count(reader: &mut Reader<'_>, width: usize) -> Result<usize, Error> {
    let count = reader.count()?;
    check_count(reader, count, width)?;
    Ok(count)
}

fn check_count(reader: &Reader<'_>, count: usize, width: usize) -> Result<(), Error> {
    if count > reader.remaining().len() / width {
        return Err(Error::Invalid("lot animation controller count"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_words(bytes: &mut Vec<u8>, words: impl IntoIterator<Item = u32>) {
        for word in words {
            bytes.extend(word.to_le_bytes());
        }
    }

    fn typed_controller(bytes: &mut Vec<u8>, tag: u32) {
        push_words(bytes, [1, tag, 1, 0]);
        bytes.push(0);
    }

    #[test]
    fn reads_wrapped_and_linked_controllers_without_consuming_the_next_component() {
        let mut data = vec![0, 0, 1]; // Key and present flag.
        push_words(&mut data, [1, 1, 3]);
        typed_controller(&mut data, 0x067c_5cab);
        push_words(&mut data, [1, 0, 0, 0]);
        typed_controller(&mut data, 0x07a1_1ba8);
        push_words(&mut data, [1, 1, 0]); // Wrapper version and a null nested controller.
        push_words(&mut data, [0; 4]); // First link trailer.
        typed_controller(&mut data, 0x0664_fb68);
        push_words(&mut data, [1, 0, 0, 0, 0]);
        push_words(&mut data, [1]); // One additional link.
        typed_controller(&mut data, 0x060c_aeef);
        push_words(&mut data, [0, 1, 0, 0, 0, 0]);

        for end in 0..data.len() {
            let mut truncated = Reader::new(&data[..end], "test truncated animation");
            assert!(read_component(&mut truncated).is_err(), "prefix {end}");
        }
        data.push(0xff);
        let mut reader = Reader::new(&data, "test animation");
        assert_eq!(read_component(&mut reader).unwrap().tracks, [(3, true)]);
        assert_eq!(reader.remaining(), [0xff]);
    }

    #[test]
    fn consumes_counted_actor_data_and_flagged_parameter_records() {
        let mut data = vec![0, 0, 1];
        push_words(&mut data, [1, 1, 3]);
        typed_controller(&mut data, 0xb489_fc2c);
        push_words(&mut data, [3, 1]);
        data.extend([0; 32]); // Resource keys.
        push_words(&mut data, [0, 1, 1, 0, 0, 1]);
        data.extend([0; 20]); // One actor value.
        push_words(&mut data, [2, 0, 0, 0, 1]); // Two parameters, the first in mode zero.
        data.extend([0; 16]);
        push_words(&mut data, [1, 0, 0, 1, 0]); // Optional section with extended word.
        data.extend([0; 66 + 28]);
        data.push(0xff);

        let mut reader = Reader::new(&data, "test animation actor controller");
        assert_eq!(read_component(&mut reader).unwrap().tracks, [(3, true)]);
        assert_eq!(reader.remaining(), [0xff]);
    }

    #[test]
    fn reports_a_null_root_controller_as_an_empty_track() {
        let mut data = vec![7, 0, 1];
        push_words(&mut data, [1, 2, 10_000, 1, 0, 5]);
        typed_controller(&mut data, 0x0664_fb68);
        push_words(&mut data, [1]);
        data.push(0xff);
        let mut reader = Reader::new(&data, "test null animation track");
        assert_eq!(
            read_component(&mut reader).unwrap(),
            Component {
                rig: 7,
                tracks: vec![(10_000, false), (5, true)]
            }
        );
        assert_eq!(reader.remaining(), [0xff]);
    }

    #[test]
    fn reads_an_animator_without_saved_controller_slots() {
        let mut reader = Reader::new(&[0x34, 0x12, 0, 0xff], "test static animator");
        assert_eq!(
            read_component(&mut reader).unwrap(),
            Component {
                rig: 0x1234,
                tracks: Vec::new()
            }
        );
        assert_eq!(reader.remaining(), [0xff]);
    }
}
