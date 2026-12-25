//! Reading and writing of the controller records.

use super::{
    AnimationState, AnimationTrack, Clip, Controller, ControllerBody, Error, Link, LinkSettings,
    Nested, Reader, Tgi, TransformBones,
};
use crate::lot::table;

const MAX_CONTROLLER_DEPTH: u8 = 32;
/// The only version the game writes for every record but a clip and a
/// transform. It reads zero the same way.
const VERSION: u32 = 1;

const TYPES: [u32; 16] = [
    0x067c_5cab,
    0xb489_fc2c,
    0x0664_fb68,
    0x060c_aeef,
    0x07a1_1ba8,
    0x075e_3ecb,
    0x075e_4c89,
    0x06c1_2d61,
    0x0664_ed68,
    0x06b2_6363,
    0x073b_9d8c,
    0x34f4_9f94,
    0x074a_5f9d,
    0x0681_c688,
    0x060d_99b1,
    0x0ba1_85df,
];

impl<'a> AnimationState<'a> {
    pub(in crate::lot::placements) fn read(reader: &mut Reader<'a>) -> Result<Self, Error> {
        let rig = u16::from_le_bytes(reader.array()?);
        if reader.array()? == [0u8] {
            return Ok(Self { rig, tracks: None });
        }
        read_version(reader, 1, "lot animation controller table")?;
        let count = bounded_count(reader, 12)?;
        let tracks = (0..count)
            .map(|_| {
                Ok(AnimationTrack {
                    priority: reader.word()?,
                    root: read_controller(reader, 0)?,
                })
            })
            .collect::<Result<_, Error>>()?;
        Ok(Self {
            rig,
            tracks: Some(tracks),
        })
    }

    /// Encodes the component the way the game writes it. An untouched track
    /// comes back byte for byte.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.rig.to_le_bytes().to_vec();
        out.push(u8::from(self.tracks.is_some()));
        if let Some(tracks) = &self.tracks {
            put(&mut out, [1, tracks.len() as u32]);
            for track in tracks {
                put(&mut out, [track.priority]);
                write_controller(track.root.as_ref(), &mut out);
            }
        }
        out
    }
}

/// Reads one controller tree; `None` is the null controller.
fn read_controller<'a>(
    reader: &mut Reader<'a>,
    depth: u8,
) -> Result<Option<Controller<'a>>, Error> {
    if depth >= MAX_CONTROLLER_DEPTH {
        return Err(Error::Invalid("lot animation controller nesting"));
    }
    read_version(reader, VERSION, "lot animation controller header")?;
    let type_id = reader.word()?;
    if type_id == 0 {
        return Ok(None);
    }
    // Before anything else is read: the error names the type and its place.
    if !TYPES.contains(&type_id) {
        return Err(Error::UnknownController(type_id));
    }
    read_version(reader, VERSION, "lot animation controller base")?;
    let serial = reader.word()?;
    let [flag] = reader.array()?;
    let body = read_body(reader, depth + 1, type_id)?;
    Ok(Some(Controller { serial, flag, body }))
}

fn read_body<'a>(
    reader: &mut Reader<'a>,
    depth: u8,
    type_id: u32,
) -> Result<ControllerBody<'a>, Error> {
    let nested = |reader: &mut Reader<'a>| -> Result<Nested<'a>, Error> {
        Ok(read_controller(reader, depth)?.map(Box::new))
    };
    // The game never saves these without the nested controller, and its
    // reader gives up on such a record before the remaining fields.
    let required = |reader: &mut Reader<'a>| -> Result<Box<Controller<'a>>, Error> {
        nested(reader)?.ok_or(Error::Invalid("empty lot animation wrapper"))
    };
    let link = |reader: &mut Reader<'a>| -> Result<Link<'a>, Error> {
        Ok(Link {
            controller: nested(reader)?,
            settings: LinkSettings {
                partner: reader.word()?,
                flags: reader.word()?,
                blend_in: float(reader)?,
                blend_out: float(reader)?,
            },
        })
    };
    let version =
        |reader: &mut Reader<'a>| read_version(reader, VERSION, "lot animation controller body");
    Ok(match type_id {
        0x067c_5cab => {
            version(reader)?;
            ControllerBody::Sequence {
                timing: reader.array()?,
                blend: float(reader)?,
                links: [link(reader)?, link(reader)?],
                queue: {
                    let count = bounded_count(reader, 24)?;
                    (0..count).map(|_| link(reader)).collect::<Result<_, _>>()?
                },
            }
        }
        0xb489_fc2c => ControllerBody::Clip(read_clip(reader)?),
        0x0664_fb68 => {
            version(reader)?;
            ControllerBody::Time
        }
        0x060c_aeef => {
            let word = reader.word()?;
            version(reader)?;
            ControllerBody::Rotate(word)
        }
        0x07a1_1ba8 => {
            version(reader)?;
            ControllerBody::HoldPose(nested(reader)?)
        }
        0x075e_3ecb => {
            version(reader)?;
            // The nested controller keeps its own time, already scaled.
            ControllerBody::TimeScale {
                nested: required(reader)?,
                timing: floats(reader)?,
            }
        }
        0x075e_4c89 => {
            version(reader)?;
            ControllerBody::SuppressEvents(required(reader)?)
        }
        0x06c1_2d61 => {
            version(reader)?;
            read_random_clip(reader)?
        }
        0x0664_ed68 => ControllerBody::Transform(read_transform_bones(reader)?),
        0x06b2_6363 => {
            version(reader)?;
            ControllerBody::RootMotion {
                rotation: floats(reader)?,
                offset: floats(reader)?,
                nested: nested(reader)?,
            }
        }
        0x073b_9d8c => {
            version(reader)?;
            ControllerBody::ConformToRoute(nested(reader)?)
        }
        0x34f4_9f94 => {
            version(reader)?;
            ControllerBody::PhaseMatchedBlend {
                nested: [required(reader)?, required(reader)?],
                blend: float(reader)?,
                seconds: float(reader)?,
            }
        }
        // The one type without a version of its own.
        0x074a_5f9d => ControllerBody::Null,
        0x0681_c688 => {
            version(reader)?;
            ControllerBody::Transition {
                nested: [nested(reader)?, nested(reader)?],
                seconds: float(reader)?,
                blend: float(reader)?,
            }
        }
        0x060d_99b1 => {
            version(reader)?;
            ControllerBody::Unused
        }
        0x0ba1_85df => {
            version(reader)?;
            ControllerBody::MotionAccumulation {
                nested: required(reader)?,
                displacement: floats(reader)?,
            }
        }
        _ => return Err(Error::UnknownController(type_id)),
    })
}

fn read_clip<'a>(reader: &mut Reader<'a>) -> Result<Clip<'a>, Error> {
    let version = read_version(reader, 3, "lot animation actor controller")?;
    let flags = reader.word()?;
    let clip = resource(reader)?;
    let mask = resource(reader)?;
    let start = reader.remaining();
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
    let data = &start[..start.len() - reader.remaining().len()];
    let playback = reader.take(match version {
        0 => 0,
        1 => 18,
        2 => 27,
        _ => 28,
    })?;
    Ok(Clip {
        version,
        flags,
        clip,
        mask,
        data: data.into(),
        playback: playback.into(),
    })
}

fn read_random_clip<'a>(reader: &mut Reader<'a>) -> Result<ControllerBody<'a>, Error> {
    let stopping = reader.array()? != [0u8];
    let count = usize::from(u16::from_le_bytes(reader.array()?));
    check_count(reader, count, 24)?;
    let mut clips = (0..count)
        .map(|_| Ok((reader.itg()?, 0., 0.)))
        .collect::<Result<Vec<_>, Error>>()?;
    for (_, weight, _) in &mut clips {
        *weight = float(reader)?;
    }
    for (_, _, repeat) in &mut clips {
        *repeat = float(reader)?;
    }
    Ok(ControllerBody::RandomClip { stopping, clips })
}

fn read_transform_bones(reader: &mut Reader<'_>) -> Result<TransformBones, Error> {
    let version = read_version(reader, 2, "lot animation transform controller")?;
    if version == 1 {
        return Ok(TransformBones::Unsaved);
    }
    let count = bounded_count(reader, 52)?;
    let bones = (0..count)
        .map(|_| Ok((reader.word()?, reader.array()?)))
        .collect::<Result<_, Error>>()?;
    Ok(TransformBones::Saved { version, bones })
}

fn write_controller(controller: Option<&Controller<'_>>, out: &mut Vec<u8>) {
    let Some(controller) = controller else {
        put(out, [VERSION, 0]);
        return;
    };
    put(
        out,
        [VERSION, controller.type_id(), VERSION, controller.serial],
    );
    out.push(controller.flag);
    match &controller.body {
        ControllerBody::Sequence {
            timing,
            blend,
            links,
            queue,
        } => {
            put(out, [VERSION]);
            out.extend(*timing);
            put_floats(out, &[*blend]);
            for link in links {
                write_link(link, out);
            }
            put(out, [queue.len() as u32]);
            for link in queue {
                write_link(link, out);
            }
        }
        ControllerBody::Clip(clip) => {
            put(out, [clip.version, clip.flags]);
            for key in [clip.clip, clip.mask] {
                put(out, [key.type_id, key.group]);
                out.extend(key.instance.to_le_bytes());
            }
            out.extend(&*clip.data);
            out.extend(&*clip.playback);
        }
        ControllerBody::Time => put(out, [VERSION]),
        ControllerBody::Rotate(word) => put(out, [*word, VERSION]),
        ControllerBody::HoldPose(nested) => {
            put(out, [VERSION]);
            write_controller(nested.as_deref(), out);
        }
        ControllerBody::TimeScale { nested, timing } => {
            put(out, [VERSION]);
            write_controller(Some(nested), out);
            put_floats(out, timing);
        }
        ControllerBody::SuppressEvents(nested) => {
            put(out, [VERSION]);
            write_controller(Some(nested), out);
        }
        ControllerBody::RandomClip { stopping, clips } => {
            put(out, [VERSION]);
            out.push(u8::from(*stopping));
            // The count was read from the same two bytes.
            out.extend((clips.len() as u16).to_le_bytes());
            for (key, ..) in clips {
                out.extend(key.instance.to_le_bytes());
                put(out, [key.type_id, key.group]);
            }
            clips.iter().for_each(|clip| put_floats(out, &[clip.1]));
            clips.iter().for_each(|clip| put_floats(out, &[clip.2]));
        }
        ControllerBody::Transform(TransformBones::Unsaved) => put(out, [1]),
        ControllerBody::Transform(TransformBones::Saved { version, bones }) => {
            put(out, [*version, bones.len() as u32]);
            for (bone, state) in bones {
                put(out, [*bone]);
                out.extend(*state);
            }
        }
        ControllerBody::RootMotion {
            rotation,
            offset,
            nested,
        } => {
            put(out, [VERSION]);
            put_floats(out, rotation);
            put_floats(out, offset);
            write_controller(nested.as_deref(), out);
        }
        ControllerBody::ConformToRoute(nested) => {
            put(out, [VERSION]);
            write_controller(nested.as_deref(), out);
        }
        ControllerBody::PhaseMatchedBlend {
            nested,
            blend,
            seconds,
        } => {
            put(out, [VERSION]);
            for nested in nested {
                write_controller(Some(nested), out);
            }
            put_floats(out, &[*blend, *seconds]);
        }
        ControllerBody::Null => {}
        ControllerBody::Transition {
            nested,
            seconds,
            blend,
        } => {
            put(out, [VERSION]);
            for nested in nested {
                write_controller(nested.as_deref(), out);
            }
            put_floats(out, &[*seconds, *blend]);
        }
        ControllerBody::Unused => put(out, [VERSION]),
        ControllerBody::MotionAccumulation {
            nested,
            displacement,
        } => {
            put(out, [VERSION]);
            write_controller(Some(nested), out);
            put_floats(out, displacement);
        }
    }
}

fn write_link(link: &Link<'_>, out: &mut Vec<u8>) {
    write_controller(link.controller.as_deref(), out);
    let settings = link.settings;
    put(out, [settings.partner, settings.flags]);
    put_floats(out, &[settings.blend_in, settings.blend_out]);
}

fn put<const N: usize>(out: &mut Vec<u8>, words: [u32; N]) {
    for word in words {
        out.extend(word.to_le_bytes());
    }
}

fn put_floats(out: &mut Vec<u8>, values: &[f32]) {
    for value in values {
        out.extend(value.to_le_bytes());
    }
}

fn resource(reader: &mut Reader<'_>) -> Result<Tgi, Error> {
    Ok(Tgi {
        type_id: reader.word()?,
        group: reader.word()?,
        instance: u64::from_le_bytes(reader.array()?),
    })
}

/// Any bit pattern: a held pose has an infinite length.
fn float(reader: &mut Reader<'_>) -> Result<f32, Error> {
    Ok(f32::from_le_bytes(reader.array()?))
}

fn floats<const N: usize>(reader: &mut Reader<'_>) -> Result<[f32; N], Error> {
    let mut values = [0.; N];
    for value in &mut values {
        *value = float(reader)?;
    }
    Ok(values)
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
