//! Record framing for persisted animation-controller state inside OBJN.

use super::{finite_float, table, types, Error, Reader, Tgi};

const MAX_CONTROLLER_DEPTH: u8 = 32;

/// One active contribution to a saved pose. Future controllers are not samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimationSample {
    pub priority: u32,
    pub clip: Tgi,
    pub mask: Option<Tgi>,
    /// Time within this iteration of the clip, in seconds.
    pub seconds: f32,
    /// Contribution within the track after the saved transitions.
    pub weight: f32,
    /// The clip plays with the left and right sides exchanged.
    pub mirrored: bool,
}

/// Saved Animation component: the rig ordinal and every saved track slot.
#[derive(Debug, PartialEq)]
pub(super) struct Component {
    pub(super) rig: u16,
    /// Track priority of each saved slot and whether its root controller is non-null.
    pub(super) tracks: Vec<(u32, bool)>,
    pub(super) samples: Vec<AnimationSample>,
}

pub(super) fn read_component(reader: &mut Reader<'_>) -> Result<Component, Error> {
    let rig = u16::from_le_bytes(reader.array()?);
    let mut samples = Vec::new();
    if reader.array::<1>()? == [0] {
        return Ok(Component {
            rig,
            tracks: Vec::new(),
            samples,
        });
    }
    read_version(reader, 1, "lot animation controller table")?;
    let count = bounded_count(reader, 12)?;
    let mut tracks = Vec::with_capacity(count);
    for _ in 0..count {
        let priority = reader.word()?;
        tracks.push((
            priority,
            read_controller(reader, 0, priority, &mut samples)?,
        ));
    }
    samples.retain(|sample| sample.weight > 0.);
    Ok(Component {
        rig,
        tracks,
        samples,
    })
}

/// Consumes one controller tree and reports whether its root is non-null.
fn read_controller(
    reader: &mut Reader<'_>,
    depth: u8,
    priority: u32,
    samples: &mut Vec<AnimationSample>,
) -> Result<bool, Error> {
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
            reader.skip(8)?;
            let blend = finite_float(reader, "animation transition weight")?;
            let link = |reader: &mut Reader<'_>, samples: &mut Vec<_>| -> Result<bool, Error> {
                let present = read_controller(reader, depth + 1, priority, samples)?;
                reader.skip(16)?;
                Ok(present)
            };
            let first = samples.len();
            link(reader, samples)?;
            let second = samples.len();
            let has_second = link(reader, samples)?;
            if blend < 0. {
                if has_second {
                    samples.drain(first..second);
                }
            } else {
                let blend = blend.min(1.);
                for sample in &mut samples[first..second] {
                    sample.weight *= 1. - blend;
                }
                for sample in &mut samples[second..] {
                    sample.weight *= blend;
                }
            }
            // The rest of the list is queued, not playing at the saved instant.
            let current = samples.len();
            let count = bounded_count(reader, 24)?;
            for _ in 0..count {
                link(reader, samples)?;
                samples.truncate(current);
            }
        }
        0xb489_fc2c => read_actor_controller(reader, priority, samples)?,
        0x0664_fb68 => {
            read_version(reader, 1, "lot animation leaf controller")?;
        }
        0x060c_aeef => {
            reader.skip(4)?;
            read_version(reader, 1, "lot animation leaf controller")?;
        }
        0x07a1_1ba8 => {
            read_version(reader, 1, "lot animation wrapped controller")?;
            read_controller(reader, depth + 1, priority, samples)?;
        }
        0x075e_3ecb => {
            read_version(reader, 1, "lot animation scaled controller")?;
            // The nested controller keeps its own time, already scaled.
            if !read_controller(reader, depth + 1, priority, samples)? {
                return Err(Error::Invalid("empty scaled lot animation controller"));
            }
            reader.skip(8)?; // Playback speed and the length at that speed.
        }
        _ => return Err(Error::Invalid("unsupported lot animation controller")),
    }
    Ok(true)
}

fn resource(reader: &mut Reader<'_>) -> Result<Tgi, Error> {
    Ok(Tgi {
        type_id: reader.word()?,
        group: reader.word()?,
        instance: u64::from_le_bytes(reader.array()?),
    })
}

fn read_actor_controller(
    reader: &mut Reader<'_>,
    priority: u32,
    samples: &mut Vec<AnimationSample>,
) -> Result<(), Error> {
    let version = read_version(reader, 3, "lot animation actor controller")?;
    let flags = reader.word()?;
    let clip = resource(reader)?;
    let mask = resource(reader)?;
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
    if version < 2 {
        reader.skip(if version == 1 { 18 } else { 0 })?;
    } else {
        let seconds = finite_float(reader, "animation clip time")?;
        reader.skip(21)?;
        let mirrored = reader.array()? != [0u8];
        reader.skip(if version == 2 { 1 } else { 2 })?;
        if clip.type_id == types::CLIP {
            samples.push(AnimationSample {
                priority,
                clip,
                mask: (mask.type_id != 0).then_some(mask),
                seconds,
                weight: 1.,
                mirrored,
            });
        }
    }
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

    fn actor(bytes: &mut Vec<u8>, version: u32, instance: u32, seconds: f32, mirrored: bool) {
        typed_controller(bytes, 0xb489_fc2c);
        push_words(bytes, [version, 0, types::CLIP, 7, instance, 1, 0, 0, 0, 0]);
        push_words(bytes, [0; 5]);
        push_words(bytes, [seconds.to_bits(), 88f32.to_bits(), 0, 0, 0, 0]);
        // Three flags, the second for a mirrored clip.
        bytes.extend([1, u8::from(mirrored), 1]);
        if version == 3 {
            bytes.push(1);
        }
    }

    #[test]
    fn carries_the_current_clip_time_and_weights_but_not_the_queue() {
        let mut data = vec![1, 0, 1];
        push_words(&mut data, [1, 1, 10_000]);
        typed_controller(&mut data, 0x067c_5cab);
        push_words(&mut data, [1, 0, 1f32.to_bits(), 0.25f32.to_bits()]);
        typed_controller(&mut data, 0x07a1_1ba8);
        push_words(&mut data, [1]);
        actor(&mut data, 2, 4, 2., true);
        push_words(&mut data, [0; 4]);
        actor(&mut data, 3, 5, 0.5, false);
        push_words(&mut data, [0, 0, 0, 0, 1]);
        actor(&mut data, 3, 6, 0., false);
        push_words(&mut data, [0; 4]);

        for end in 0..data.len() {
            assert!(read_component(&mut Reader::new(&data[..end], "truncated")).is_err());
        }
        let samples = read_component(&mut Reader::new(&data, "blend"))
            .unwrap()
            .samples;
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0].priority, 10_000);
        assert_eq!(
            samples[0].clip,
            Tgi {
                type_id: types::CLIP,
                group: 7,
                instance: 0x1_0000_0004
            }
        );
        assert_eq!(samples[0].seconds, 2.);
        assert_eq!(samples[0].weight, 0.75);
        assert!(samples[0].mirrored);
        assert!(!samples[1].mirrored);
        assert_eq!(samples[1].clip.instance, 0x1_0000_0005);
        assert_eq!(samples[1].seconds, 0.5);
        assert_eq!(samples[1].weight, 0.25);

        let factor = 3 + 12 + 17 + 12;
        data[factor..factor + 4].copy_from_slice(&(-1f32).to_le_bytes());
        let samples = read_component(&mut Reader::new(&data, "inactive"))
            .unwrap()
            .samples;
        assert_eq!(samples.len(), 1);
        assert_eq!(
            (samples[0].clip.instance, samples[0].weight),
            (0x1_0000_0005, 1.)
        );
        data[factor..factor + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(read_component(&mut Reader::new(&data, "invalid")).is_err());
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
    fn reads_a_controller_played_at_another_speed() {
        let mut data = vec![0, 0, 1];
        push_words(&mut data, [1, 1, 10_000]);
        typed_controller(&mut data, 0x075e_3ecb);
        push_words(&mut data, [1]);
        let nested = data.len();
        actor(&mut data, 3, 4, 2., false);
        let tail = data.len();
        push_words(&mut data, [1.5f32.to_bits(), 3f32.to_bits()]); // Speed and scaled length.

        for end in 0..data.len() {
            assert!(read_component(&mut Reader::new(&data[..end], "truncated")).is_err());
        }
        data.push(0xff);
        let mut reader = Reader::new(&data, "test scaled animation");
        let component = read_component(&mut reader).unwrap();
        assert_eq!(component.tracks, [(10_000, true)]);
        // The nested controller keeps the time of the clip itself.
        assert_eq!(component.samples.len(), 1);
        assert_eq!(component.samples[0].seconds, 2.);
        assert_eq!(reader.remaining(), [0xff]);

        // A held pose has speed zero, so its length is infinite.
        let mut held = data.clone();
        held[tail..tail + 4].copy_from_slice(&0f32.to_le_bytes());
        held[tail + 4..tail + 8].copy_from_slice(&f32::INFINITY.to_le_bytes());
        let mut reader = Reader::new(&held, "test held pose");
        assert_eq!(read_component(&mut reader).unwrap().samples[0].seconds, 2.);
        assert_eq!(reader.remaining(), [0xff]);

        // The game never saves a scaled controller without a nested one.
        data.splice(nested..tail, [1, 0, 0, 0, 0, 0, 0, 0]);
        assert!(read_component(&mut Reader::new(&data, "test empty scale")).is_err());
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
                tracks: vec![(10_000, false), (5, true)],
                samples: Vec::new(),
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
                tracks: Vec::new(),
                samples: Vec::new(),
            }
        );
        assert_eq!(reader.remaining(), [0xff]);
    }
}
