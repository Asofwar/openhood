//! Ambient sound layers of a world: the per-world layer lists and the layer
//! records they name.
//!
//! A layer is an audio event record that repeatedly starts another event
//! (its `sound`). A global layer plays it without a position; a distributed
//! layer plays it at world emitters of one type near the listener. Both are
//! switched on and off by primitives that map a game input through a curve.

use crate::audio_tuning::{properties, Error, Reader};

const TYPE: u32 = 0xB10F_785D;
const GLOBAL: u32 = 0x5757_2DAC;
const DISTRIBUTED: u32 = 0x0D10_AF00;
const SOUND: u32 = 0x2523_8AE2;
const DELAY: u32 = 0x1552_5BAA;
const POLYPHONY: u32 = 0xBAF7_F4F9;
const STOP_WHEN_DISABLED: u32 = 0x3705_4B49;
const EMITTER: u32 = 0x9F2F_44FD;
const RADIUS: u32 = 0x2E65_B70F;
const PRIMITIVES: u32 = 0x3DA0_A727;
const UNSIGNED: u16 = 0x000A;
const FLOAT: u16 = 0x000D;
const ASCII: u16 = 0x0012;
const UTF16: u16 = 0x0013;
const REFERENCE: u16 = 0x03E8;

/// Listener curve: distance ahead of the eye of the emitter listener.
pub const LISTENER_FORWARD: u32 = 0x0A14_95CB;
/// Listener curve: height of the emitter listener above the camera target.
pub const LISTENER_HEIGHT: u32 = 0x1607_4FA6;
/// Listener curve: shift of the focus listener along the view.
pub const LISTENER_FOCUS_SHIFT: u32 = 0xF8DE_B1C3;

/// `isenabled`: a layer runs while this target is not zero.
pub const IS_ENABLED: u32 = 0x12F4_AE88;
/// `polyphony` as a primitive target.
pub const POLYPHONY_TARGET: u32 = POLYPHONY;
/// The most voices one layer keeps.
pub const MAX_LAYER_VOICES: u32 = 32;

/// Lower-case FNV-1 hash used for property keys and primitive targets.
pub fn name_hash(name: &str) -> u32 {
    name.bytes().fold(0x811C_9DC5_u32, |hash, byte| {
        hash.wrapping_mul(0x0100_0193) ^ u32::from(byte.to_ascii_lowercase())
    })
}

/// Where a layer places its sounds.
#[derive(Clone, Debug, PartialEq)]
pub enum LayerKind {
    /// Without a position.
    Global,
    /// At world emitters whose type hash is `emitter`, within `radius` of
    /// the listener.
    Distributed { emitter: u32, radius: f32 },
}

/// `target:input:curve`: the curve applied to a game input sets a layer
/// property.
#[derive(Clone, Debug, PartialEq)]
pub struct Primitive {
    /// Name hash of the property set (see [`IS_ENABLED`]).
    pub target: u32,
    /// Lower-case input name, such as `timeofday` or `israin`.
    pub input: String,
    /// The curve as `x, y` pairs; `None` passes the input through.
    pub curve: Option<Vec<f32>>,
}

/// One ambient layer record.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub kind: LayerKind,
    /// Catalog instance of the event the layer starts.
    pub sound: u64,
    /// Seconds between starts.
    pub delay: f32,
    /// Voices the layer keeps at most (no more than [`MAX_LAYER_VOICES`]).
    pub polyphony: u32,
    /// Stop the layer's voices while it is disabled (`37054B49`, default on).
    pub stop_when_disabled: bool,
    pub primitives: Vec<Primitive>,
}

/// A polyphony read as a float keeps its magnitude without the fraction;
/// any value is capped at [`MAX_LAYER_VOICES`].
pub fn layer_polyphony(value: f32) -> u32 {
    (value.abs().trunc().min(u32::MAX as f32) as u32).min(MAX_LAYER_VOICES)
}

/// Float array properties of a record (flags `0x009C`), such as the
/// `x, y` pairs of the curves in the mixer's `listener` record.
pub fn float_arrays(bytes: &[u8]) -> Result<std::collections::HashMap<u32, Vec<f32>>, Error> {
    let mut arrays = std::collections::HashMap::new();
    properties(bytes, |property| {
        if (property.kind, property.flags) == (FLOAT, 0x009C) {
            let mut value = Reader(property.bytes);
            let mut values = Vec::with_capacity(property.length);
            for _ in 0..property.length {
                values.push(f32::from_be_bytes(value.array()?));
            }
            arrays.insert(property.key, values);
        }
        Ok(())
    })?;
    Ok(arrays)
}

const UPDATE_PERIOD: u32 = 0xCB3F_671D;
const POINT_COUNT: u32 = 0xECBB_5B04;

/// Settings of an area probe record (the mixer's `water` and `pond`):
/// how many updates apart it samples, and the circle of points it tests.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AreaProbe {
    /// `updateperiod`: updates between two samples.
    pub update_period: Option<u32>,
    /// `radius` of the circle in metres.
    pub radius: Option<f32>,
    /// Number of points on the circle (`ECBB5B04`, name not known).
    pub points: Option<u32>,
}

/// Reads the scalar settings of an area probe record; other properties
/// and other layouts are skipped.
pub fn parse_area_probe(bytes: &[u8]) -> Result<AreaProbe, Error> {
    let mut probe = AreaProbe::default();
    properties(bytes, |property| {
        let mut value = Reader(property.bytes);
        match (property.key, property.kind, property.flags) {
            (UPDATE_PERIOD, UNSIGNED, 0) => {
                probe.update_period = Some(u32::from_be_bytes(value.array()?))
            }
            (POINT_COUNT, UNSIGNED, 0) => probe.points = Some(u32::from_be_bytes(value.array()?)),
            (RADIUS, FLOAT, 0) => {
                probe.radius = Some(f32::from_be_bytes(value.array()?)).filter(|r| r.is_finite())
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(probe)
}

/// Reads an ambient layer. `None` when the record is not a layer: no known
/// `type`, no `sound`, no `delay` or no `polyphony`, or a distributed layer
/// without its emitter type and radius.
pub fn parse_layer(bytes: &[u8]) -> Result<Option<Layer>, Error> {
    let mut kind = None;
    let mut sound = None;
    let mut delay = None;
    let mut polyphony_unsigned = None;
    let mut polyphony_float = None;
    let mut stop_when_disabled = true;
    let mut emitter = None;
    let mut radius = None;
    let mut primitive_names = Vec::new();
    let mut curves = std::collections::HashMap::new();
    properties(bytes, |property| {
        let mut value = Reader(property.bytes);
        match (property.key, property.kind, property.flags) {
            (TYPE, UNSIGNED, 0) => kind = Some(u32::from_be_bytes(value.array()?)),
            (SOUND, REFERENCE, _) if property.length == 1 => {
                sound = Some(u64::from_le_bytes(value.array()?))
            }
            (DELAY, FLOAT, 0) => delay = Some(f32::from_be_bytes(value.array()?)),
            (POLYPHONY, UNSIGNED, 0) => {
                polyphony_unsigned = Some(u32::from_be_bytes(value.array()?))
            }
            (POLYPHONY, FLOAT, 0) => polyphony_float = Some(f32::from_be_bytes(value.array()?)),
            (STOP_WHEN_DISABLED, 1, 0) => stop_when_disabled = value.array::<1>()?[0] != 0,
            (EMITTER, UNSIGNED, 0) => emitter = Some(u32::from_be_bytes(value.array()?)),
            (RADIUS, FLOAT, 0) => radius = Some(f32::from_be_bytes(value.array()?)),
            (PRIMITIVES, ASCII | UTF16, _) => {
                primitive_names.extend(strings(property.kind, property.length, property.bytes)?)
            }
            (key, FLOAT, 0x009C) => {
                curves.insert(key, float_array(property.length, property.bytes)?);
            }
            _ => {}
        }
        Ok(())
    })?;
    let kind = match kind {
        Some(GLOBAL) => LayerKind::Global,
        Some(DISTRIBUTED) => match emitter.zip(radius) {
            Some((emitter, radius)) => LayerKind::Distributed { emitter, radius },
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    let Some(polyphony) = polyphony_unsigned
        .map(|n| n.min(MAX_LAYER_VOICES))
        .or(polyphony_float.map(layer_polyphony))
    else {
        return Ok(None);
    };
    let (Some(sound), Some(delay)) = (sound.filter(|s| *s != 0), delay) else {
        return Ok(None);
    };
    let primitives = resolve_primitives(&primitive_names, |key| curves.get(&key));
    Ok(Some(Layer {
        kind,
        sound,
        delay,
        polyphony,
        stop_when_disabled,
        primitives,
    }))
}

/// Primitives from their `target:input:curve` strings; the curve is looked
/// up by the FNV-1 hash of its name. A string without a target or an input,
/// or naming a curve that `curve` does not find, is dropped.
pub fn resolve_primitives<'a>(
    names: &[String],
    curve: impl Fn(u32) -> Option<&'a Vec<f32>>,
) -> Vec<Primitive> {
    names
        .iter()
        .filter_map(|text| {
            let mut fields = text.split(':');
            let target = fields.next().filter(|t| !t.is_empty())?;
            let input = fields.next().filter(|i| !i.is_empty())?;
            let curve = match fields.next().filter(|c| !c.is_empty()) {
                Some(name) => Some(curve(name_hash(name))?.clone()),
                None => None,
            };
            Some(Primitive {
                target: name_hash(target),
                input: input.to_ascii_lowercase(),
                curve,
            })
        })
        .collect()
}

/// The strings of an ASCII or UTF-16 array property: each a big-endian
/// length in code units, then the units.
pub(crate) fn strings(kind: u16, length: usize, bytes: &[u8]) -> Result<Vec<String>, Error> {
    let mut value = Reader(bytes);
    let mut names = Vec::with_capacity(length.min(bytes.len() / 4));
    for _ in 0..length {
        let units = u32::from_be_bytes(value.array()?) as usize;
        names.push(if kind == UTF16 {
            let raw = value.take(units.checked_mul(2).ok_or(Error::Truncated)?)?;
            String::from_utf16_lossy(
                &raw.chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .collect::<Vec<_>>(),
            )
        } else {
            String::from_utf8_lossy(value.take(units)?).into_owned()
        });
    }
    Ok(names)
}

/// The big-endian floats of a float array property.
pub(crate) fn float_array(length: usize, bytes: &[u8]) -> Result<Vec<f32>, Error> {
    let mut value = Reader(bytes);
    let mut values = Vec::with_capacity(length.min(bytes.len() / 4));
    for _ in 0..length {
        values.push(f32::from_be_bytes(value.array()?));
    }
    Ok(values)
}

/// The world part of a list name from the stem of the world's file name.
/// The mixer joins the two words of `Oasis Landing` only; every other stem
/// is used as it is.
pub fn layer_world_name(stem: &str) -> String {
    if stem == "Oasis Landing" {
        "OasisLanding".to_owned()
    } else {
        stem.to_owned()
    }
}

/// Candidate list names, in the order the mixer tries them: the world name
/// (see [`layer_world_name`]), then the plain list; for each, every
/// combination of the installed suffixes (in their given order), most
/// suffixes first.
pub fn layer_list_names(world: Option<&str>, suffixes: &[&str]) -> Vec<String> {
    let mut bases = Vec::new();
    if let Some(world) = world.filter(|w| !w.is_empty()) {
        bases.push(format!("layers_{world}"));
    }
    bases.push("layers".to_owned());
    let count = suffixes.len().min(16);
    let mut masks: Vec<u32> = (0..1u32 << count).collect();
    // More suffixes first; among equal counts, the lower mask first.
    masks.sort_by_key(|mask| (std::cmp::Reverse(mask.count_ones()), *mask));
    let mut names = Vec::new();
    for base in bases {
        for &mask in &masks {
            let mut name = base.clone();
            for (index, suffix) in suffixes.iter().take(count).enumerate() {
                if mask & (1 << index) != 0 {
                    name.push_str(suffix);
                }
            }
            names.push(name);
        }
    }
    names
}

/// The layer event names of the first candidate list present in the
/// layer-list record (see [`layer_list_names`]).
pub fn layer_list(bytes: &[u8], candidates: &[String]) -> Result<Option<Vec<String>>, Error> {
    let mut lists = std::collections::HashMap::new();
    properties(bytes, |property| {
        if matches!(property.kind, ASCII | UTF16) {
            lists.insert(
                property.key,
                strings(property.kind, property.length, property.bytes)?,
            );
        }
        Ok(())
    })?;
    Ok(candidates
        .iter()
        .find_map(|name| lists.remove(&name_hash(name))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_match_the_property_names() {
        for (name, key) in [
            ("type", TYPE),
            ("global", GLOBAL),
            ("distributed", DISTRIBUTED),
            ("sound", SOUND),
            ("delay", DELAY),
            ("polyphony", POLYPHONY),
            ("radius", RADIUS),
            ("updateperiod", UPDATE_PERIOD),
            ("primitives", PRIMITIVES),
            ("isenabled", IS_ENABLED),
            ("tree", 0xC602_CD31),
            ("layers", 0xC49B_97A3),
            ("layers_IslaParadiso", 0x397D_557A),
            ("layers_pets_seasons", 0x1CBA_5837),
        ] {
            assert_eq!(name_hash(name), key, "{name}");
        }
    }

    #[test]
    fn area_probes_read_their_period_radius_and_point_count() {
        let mut bytes = 3u32.to_be_bytes().to_vec();
        for (key, kind, value) in [
            (UPDATE_PERIOD, UNSIGNED, 5u32.to_be_bytes()),
            (RADIUS, FLOAT, 30f32.to_be_bytes()),
            (POINT_COUNT, UNSIGNED, 30u32.to_be_bytes()),
        ] {
            bytes.extend(key.to_be_bytes());
            bytes.extend(kind.to_be_bytes());
            bytes.extend(0u16.to_be_bytes());
            bytes.extend(value);
        }
        assert_eq!(
            parse_area_probe(&bytes).unwrap(),
            AreaProbe {
                update_period: Some(5),
                radius: Some(30.),
                points: Some(30),
            }
        );
        assert!(parse_area_probe(&bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn list_names_try_every_suffix_combination_largest_first() {
        assert_eq!(
            layer_list_names(Some("IslaParadiso"), &["_pets", "_seasons"]),
            [
                "layers_IslaParadiso_pets_seasons",
                "layers_IslaParadiso_pets",
                "layers_IslaParadiso_seasons",
                "layers_IslaParadiso",
                "layers_pets_seasons",
                "layers_pets",
                "layers_seasons",
                "layers",
            ]
        );
        assert_eq!(layer_list_names(None, &[]), ["layers"]);
    }

    #[test]
    fn polyphony_from_a_float_is_truncated_and_capped() {
        assert_eq!(layer_polyphony(-2.9), 2);
        assert_eq!(layer_polyphony(100.), MAX_LAYER_VOICES);
    }
}
