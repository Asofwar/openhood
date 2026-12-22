//! Object sound event keys and supported AUDT properties.

use oh_dbpf::Tgi;

use crate::types::AUDT;

const AUDIO_GROUP: u32 = 0x0014_07EC;
const PROPERTY_SET: u32 = 0x02B9_F662;
const MAX_DISTANCE: u32 = 0x0359_3710;
const MIN_DISTANCE: u32 = 0x0F61_6B72;
const GAIN: u32 = 0x25DF_0108;
const PARENT: u32 = 0x5F63_17D5;
const ATTACK: u32 = 0x98AC_8996;
const RELEASE: u32 = 0xE8AB_99B9;
const MINIMUM_QUALITY: u32 = 0xB255_0953;
const SAMPLES: u32 = 0x701E_D91E;
const ROLLOFF: u32 = 0x2406_A047;
const OUT_OF_RANGE: u32 = 0x6DD0_8218;
const POSITIONAL: u32 = 0x12D2_A4D4;
const OUT_OF_RANGE_FALLBACK: u32 = 0x3C10_C7B9;
const LOWPASS_CURVE: u32 = 0x0F70_317C;
const HIGHPASS_CURVE: u32 = 0x09D0_B38E;
const PRIORITY_CURVE: u32 = 0x1E4D_B1EB;
const POLYPHONY: u32 = 0xBAF7_F4F9;
const POLYPHONY_MODE: u32 = 0x07F2_8ACC;
const IS_VIRTUAL: u32 = 0xBA13_4192;
const SOUND_TYPE: u32 = 0x5199_7DB2;
const PROBABILITY: u32 = 0x8FC9_308E;
const RANDOM_GAIN: u32 = 0x02FB_13C1;
const GROUPS: u32 = 0x7CB8_1A35;
const PLAYER: u32 = 0x6610_C2BD;
const PITCH: u32 = 0x71BC_3009;
const MUMMY_LOWPASS: u32 = 0x49CB_23B0;
const PRIMITIVES: u32 = 0x3DA0_A727;
const EARLY_FADE: u32 = 0x6257_EB2A;
/// Name hashes of the mixer's voice types, by type index: `default`,
/// `ambience`, `footstep`, `music`, `sting`, an unnamed type and `vox`.
pub const SOUND_TYPES: [u32; 7] = [
    0x2EA8_FB98,
    0x0517_4939,
    0x6F39_4B77,
    0xEDF0_36D6,
    0x687A_9528,
    0x5C77_0DB7,
    0x2068_1CD4,
];
/// `polyphonymode` value that refuses a voice past the limit.
pub const POLYPHONY_BLOCK: u32 = 0xEE83_47B0;
/// `polyphonymode` value that replaces a playing voice past the limit.
pub const POLYPHONY_STEAL: u32 = 0x556F_EA66;
const UNSIGNED: u16 = 0x000A;
const FLOAT: u16 = 0x000D;
const ASCII: u16 = 0x0012;
const UTF16: u16 = 0x0013;
const REFERENCE: u16 = 0x03E8;

/// Returns the catalog key of an ASCII sound event name.
pub fn event_key(name: &str) -> Tgi {
    let instance = name.bytes().fold(0xCBF2_9CE4_8422_2325_u64, |hash, byte| {
        hash.wrapping_mul(0x0100_0000_01B3) ^ u64::from(byte.to_ascii_lowercase())
    });
    Tgi {
        type_id: AUDT,
        group: AUDIO_GROUP,
        instance,
    }
}

/// Literal, locally defined properties. Absent properties may come from a parent.
#[derive(Debug, Default, PartialEq)]
pub struct Tuning {
    /// Gain multiplier.
    pub gain: Option<f32>,
    /// Fade-in duration in seconds.
    pub attack: Option<f32>,
    /// Soft-stop duration in seconds.
    pub release: Option<f32>,
    /// Near limit of the sound's distance response.
    pub min_distance: Option<f32>,
    /// Far limit of the sound's distance response.
    pub max_distance: Option<f32>,
    /// The property resource used as a parent by the native resolver.
    pub parent: Option<Tgi>,
    /// Required mixer quality; native voice creation rejects a lower level.
    pub minimum_quality: Option<i32>,
    /// Sample references as authored, including default type and group sentinels.
    pub samples: Option<Vec<Tgi>>,
    /// What plays the samples (`6610C2BD`): the SNR resource type, or
    /// another player such as the one of the user's own music.
    pub player: Option<u32>,
    /// Strength of the inverse-distance response; zero keeps the level constant.
    pub rolloff: Option<f32>,
    /// Starts the voice even when the listener is beyond the far limit.
    pub out_of_range: Option<bool>,
    /// Read for `out_of_range` when that property is absent or false.
    pub out_of_range_fallback: Option<bool>,
    /// The voice is placed in the world and heard relative to the listener.
    pub positional: Option<bool>,
    /// Low-pass cutoff in hertz by listener distance, as `x, y` pairs.
    pub lowpass_curve: Option<Vec<f32>>,
    /// High-pass cutoff in hertz by listener distance, as `x, y` pairs.
    pub highpass_curve: Option<Vec<f32>>,
    /// Priority weight by normalized distance, as `x, y` pairs.
    pub priority_curve: Option<Vec<f32>>,
    /// Voices of the event that may sound at once (`polyphony`).
    pub polyphony: Option<u32>,
    /// Name hash of the action past the limit (`polyphonymode`), such as
    /// [`POLYPHONY_BLOCK`] or [`POLYPHONY_STEAL`].
    pub polyphony_mode: Option<u32>,
    /// The voice ignores voice limits and is never replaced (`isvirtual`).
    pub is_virtual: Option<bool>,
    /// Name hash of the voice type (`soundtype`), one of [`SOUND_TYPES`].
    pub sound_type: Option<u32>,
    /// Chance that a play produces a voice (`probability`).
    pub probability: Option<f32>,
    /// Range `[min, max]` of a random gain factor rolled per play
    /// (`randomgain`), as authored.
    pub random_gain: Option<Vec<f32>>,
    /// The voice fades out `release` seconds before its sample ends; a
    /// playlist crossfades into its next sample (`6257EB2A`).
    pub early_fade: Option<bool>,
    /// `target:input:curve` strings (`primitives`), as authored.
    pub primitives: Option<Vec<String>>,
    /// Name hashes of the mix groups whose gain and pause the voice
    /// follows (`groups`).
    pub groups: Option<Vec<u32>>,
    /// Playback rate ratio of the voice (`pitch`).
    pub pitch: Option<f32>,
    /// Low-pass cutoff in hertz a voice starts with when its sim is a
    /// mummy (`49CB23B0`).
    pub mummy_lowpass: Option<f32>,
    /// Every float array of the record by key, the curves the primitives
    /// name among them.
    pub curves: std::collections::BTreeMap<u32, Vec<f32>>,
}

impl Tuning {
    /// Fill each property this record does not define from a parent record.
    pub fn inherit(&mut self, parent: Tuning) {
        self.gain = self.gain.or(parent.gain);
        self.attack = self.attack.or(parent.attack);
        self.release = self.release.or(parent.release);
        self.min_distance = self.min_distance.or(parent.min_distance);
        self.max_distance = self.max_distance.or(parent.max_distance);
        self.parent = parent.parent;
        self.minimum_quality = self.minimum_quality.or(parent.minimum_quality);
        self.samples = self.samples.take().or(parent.samples);
        self.player = self.player.or(parent.player);
        self.rolloff = self.rolloff.or(parent.rolloff);
        self.out_of_range = self.out_of_range.or(parent.out_of_range);
        self.out_of_range_fallback = self.out_of_range_fallback.or(parent.out_of_range_fallback);
        self.positional = self.positional.or(parent.positional);
        self.lowpass_curve = self.lowpass_curve.take().or(parent.lowpass_curve);
        self.highpass_curve = self.highpass_curve.take().or(parent.highpass_curve);
        self.priority_curve = self.priority_curve.take().or(parent.priority_curve);
        self.polyphony = self.polyphony.or(parent.polyphony);
        self.polyphony_mode = self.polyphony_mode.or(parent.polyphony_mode);
        self.is_virtual = self.is_virtual.or(parent.is_virtual);
        self.sound_type = self.sound_type.or(parent.sound_type);
        self.probability = self.probability.or(parent.probability);
        self.random_gain = self.random_gain.take().or(parent.random_gain);
        self.primitives = self.primitives.take().or(parent.primitives);
        self.groups = self.groups.take().or(parent.groups);
        self.pitch = self.pitch.or(parent.pitch);
        self.mummy_lowpass = self.mummy_lowpass.or(parent.mummy_lowpass);
        self.early_fade = self.early_fade.or(parent.early_fade);
        for (key, curve) in parent.curves {
            self.curves.entry(key).or_insert(curve);
        }
    }

    /// The primitives with their curves, looked up through the whole
    /// inheritance chain.
    pub fn resolved_primitives(&self) -> Vec<crate::audio_layers::Primitive> {
        self.primitives.as_deref().map_or_else(Vec::new, |names| {
            crate::audio_layers::resolve_primitives(names, |key| self.curves.get(&key))
        })
    }
}

/// The type index of a `soundtype` value; an absent or unknown type is
/// the `default` type 0.
pub fn sound_type_index(sound_type: Option<u32>) -> usize {
    sound_type
        .and_then(|hash| SOUND_TYPES.iter().position(|&known| known == hash))
        .unwrap_or(0)
}

/// Reads the mixer's voice limits per type from the `polyphony` record:
/// for each of [`SOUND_TYPES`], three unsigned limits for mixer quality
/// 1, 2 and 3. Entries of another shape are not loaded.
pub fn sound_type_limits(bytes: &[u8]) -> Result<[Option<[u32; 3]>; 7], Error> {
    let mut limits = [None; 7];
    properties(bytes, |property| {
        let Some(index) = SOUND_TYPES.iter().position(|&key| key == property.key) else {
            return Ok(());
        };
        if property.kind != UNSIGNED || property.flags & 0x30 == 0 || property.length != 3 {
            return Ok(());
        }
        let mut value = Reader(property.bytes);
        limits[index] = Some([
            u32::from_be_bytes(value.array()?),
            u32::from_be_bytes(value.array()?),
            u32::from_be_bytes(value.array()?),
        ]);
        Ok(())
    })?;
    Ok(limits)
}

/// A tuning layout outside the validated subset or an invalid value.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("truncated audio tuning data")]
    Truncated,
    #[error("unrecognized audio property layout (property {key:08X}, type {kind:04X}, flags {flags:04X})")]
    Layout { key: u32, kind: u16, flags: u16 },
    #[error("invalid or repeated audio tuning property {0:08X}")]
    Property(u32),
    #[error("trailing data after audio tuning properties")]
    Trailing,
}

/// Reads known properties and validates record boundaries without resolving inheritance.
pub fn parse(bytes: &[u8]) -> Result<Tuning, Error> {
    let mut tuning = Tuning::default();
    properties(
        bytes,
        |Property {
             key,
             kind,
             flags,
             length,
             bytes,
         }| {
            let layout = || Error::Layout { key, kind, flags };
            let mut value = Reader(bytes);
            let destination = match key {
                ATTACK => &mut tuning.attack,
                RELEASE => &mut tuning.release,
                GAIN => &mut tuning.gain,
                MIN_DISTANCE => &mut tuning.min_distance,
                MAX_DISTANCE => &mut tuning.max_distance,
                ROLLOFF => &mut tuning.rolloff,
                // The voice reads these with unsigned lookups, which skip
                // other value types (float polyphony, a reference as the
                // mode); the voice then keeps its defaults.
                POLYPHONY | POLYPHONY_MODE | SOUND_TYPE | PLAYER => {
                    if (kind, flags) != (UNSIGNED, 0) {
                        return Ok(());
                    }
                    let field = match key {
                        POLYPHONY => &mut tuning.polyphony,
                        POLYPHONY_MODE => &mut tuning.polyphony_mode,
                        PLAYER => &mut tuning.player,
                        _ => &mut tuning.sound_type,
                    };
                    if field.replace(u32::from_be_bytes(value.array()?)).is_some() {
                        return Err(Error::Property(key));
                    }
                    return Ok(());
                }
                OUT_OF_RANGE | OUT_OF_RANGE_FALLBACK | POSITIONAL | IS_VIRTUAL | EARLY_FADE => {
                    if (kind, flags) != (1, 0) {
                        return Err(layout());
                    }
                    let flag = match key {
                        OUT_OF_RANGE => &mut tuning.out_of_range,
                        OUT_OF_RANGE_FALLBACK => &mut tuning.out_of_range_fallback,
                        IS_VIRTUAL => &mut tuning.is_virtual,
                        EARLY_FADE => &mut tuning.early_fade,
                        _ => &mut tuning.positional,
                    };
                    if flag.replace(value.array::<1>()?[0] != 0).is_some() {
                        return Err(Error::Property(key));
                    }
                    return Ok(());
                }
                LOWPASS_CURVE | HIGHPASS_CURVE | PRIORITY_CURVE => {
                    if (kind, flags) != (FLOAT, 0x009C) {
                        return Err(layout());
                    }
                    let curve = match key {
                        LOWPASS_CURVE => &mut tuning.lowpass_curve,
                        HIGHPASS_CURVE => &mut tuning.highpass_curve,
                        _ => &mut tuning.priority_curve,
                    };
                    let values = crate::audio_layers::float_array(length, bytes)?;
                    tuning.curves.insert(key, values.clone());
                    if curve.replace(values).is_some() {
                        return Err(Error::Property(key));
                    }
                    return Ok(());
                }
                MINIMUM_QUALITY => {
                    if (kind, flags) != (0x0009, 0) {
                        return Err(layout());
                    }
                    if tuning
                        .minimum_quality
                        .replace(i32::from_be_bytes(value.array()?))
                        .is_some()
                    {
                        return Err(Error::Property(key));
                    }
                    return Ok(());
                }
                SAMPLES => {
                    // A list has flags `0x009C`. Flags `0x001C` are the
                    // single-key form that the parent uses; only one item
                    // is known in that form.
                    let known = match flags {
                        0x009C => true,
                        0x001C => length == 1,
                        _ => false,
                    };
                    if kind != REFERENCE || !known {
                        return Err(layout());
                    }
                    let mut samples = Vec::with_capacity(length);
                    for _ in 0..length {
                        samples.push(Tgi {
                            instance: u64::from_le_bytes(value.array()?),
                            type_id: u32::from_le_bytes(value.array()?),
                            group: u32::from_le_bytes(value.array()?),
                        });
                    }
                    if tuning.samples.replace(samples).is_some() {
                        return Err(Error::Property(key));
                    }
                    return Ok(());
                }
                // Other layouts of these are not read by the voice.
                PITCH | MUMMY_LOWPASS => {
                    if (kind, flags) == (FLOAT, 0) {
                        let number = f32::from_be_bytes(value.array()?);
                        let field = if key == PITCH {
                            &mut tuning.pitch
                        } else {
                            &mut tuning.mummy_lowpass
                        };
                        if number.is_finite() && field.replace(number).is_some() {
                            return Err(Error::Property(key));
                        }
                    }
                    return Ok(());
                }
                PROBABILITY => {
                    if (kind, flags) == (FLOAT, 0) {
                        let number = f32::from_be_bytes(value.array()?);
                        if number.is_finite() && tuning.probability.replace(number).is_some() {
                            return Err(Error::Property(key));
                        }
                    }
                    return Ok(());
                }
                RANDOM_GAIN => {
                    if kind == FLOAT && flags & 0x30 != 0 {
                        let mut values = Vec::with_capacity(length);
                        for _ in 0..length {
                            values.push(f32::from_be_bytes(value.array()?));
                        }
                        if tuning.random_gain.replace(values).is_some() {
                            return Err(Error::Property(key));
                        }
                    }
                    return Ok(());
                }
                GROUPS => {
                    if kind == UNSIGNED && flags & 0x30 != 0 {
                        let mut groups = Vec::with_capacity(length);
                        for _ in 0..length {
                            groups.push(u32::from_be_bytes(value.array()?));
                        }
                        if tuning.groups.replace(groups).is_some() {
                            return Err(Error::Property(key));
                        }
                    }
                    return Ok(());
                }
                PARENT => {
                    if (kind, flags, length) != (REFERENCE, 0x001C, 1) {
                        return Err(layout());
                    }
                    let instance = u64::from_le_bytes(value.array()?);
                    let type_id = u32::from_le_bytes(value.array()?);
                    let group = u32::from_le_bytes(value.array()?);
                    let parent = Tgi {
                        type_id: if matches!(type_id, 0 | u32::MAX) {
                            PROPERTY_SET
                        } else {
                            type_id
                        },
                        group: if group & 0x00FF_FFFF == 0 || group == u32::MAX {
                            AUDIO_GROUP
                        } else {
                            group
                        },
                        instance,
                    };
                    if tuning.parent.replace(parent).is_some() {
                        return Err(Error::Property(key));
                    }
                    return Ok(());
                }
                PRIMITIVES if matches!(kind, ASCII | UTF16) => {
                    let names = crate::audio_layers::strings(kind, length, bytes)?;
                    if tuning.primitives.replace(names).is_some() {
                        return Err(Error::Property(key));
                    }
                    return Ok(());
                }
                _ if (kind, flags) == (FLOAT, 0x009C) => {
                    let values = crate::audio_layers::float_array(length, bytes)?;
                    if tuning.curves.insert(key, values).is_some() {
                        return Err(Error::Property(key));
                    }
                    return Ok(());
                }
                _ => return Ok(()),
            };
            if (kind, flags) != (FLOAT, 0) {
                return Err(layout());
            }
            let number = f32::from_be_bytes(value.array()?);
            if !number.is_finite() || destination.replace(number).is_some() {
                return Err(Error::Property(key));
            }
            Ok(())
        },
    )?;
    Ok(tuning)
}

/// Modifier key of the sim voice modifier (`vox`).
pub const SIM_MODIFIER: u32 = 0x2068_1CD4;
/// Modifier key of the object quality modifier (`objectquality`).
pub const QUALITY_MODIFIER: u32 = 0x51C4_ACEF;
/// Entry of the modifiers table that names the skills with a modifier.
const SKILL_NAMES: u32 = 0xC499_357C;

/// The lowercase FNV-32 of an ASCII name, as the modifiers table keys
/// event names and skill modifiers.
pub fn name_hash(text: &str) -> u32 {
    text.bytes().fold(0x811C_9DC5_u32, |hash, byte| {
        hash.wrapping_mul(0x0100_0193) ^ u32::from(byte.to_ascii_lowercase())
    })
}

/// The audio `modifiers` table: for an event name or name prefix, the keys
/// of the script modifiers that rewrite the name before the event is
/// looked up; and the skills that have a modifier, keyed by name hash.
#[derive(Debug, Default, PartialEq)]
pub struct Modifiers {
    /// Modifier keys by the hash of a full event name or of a prefix
    /// through its first underscore.
    pub lists: std::collections::HashMap<u32, Vec<u32>>,
    /// Skill names, each a modifier keyed by [`name_hash`].
    pub skills: Vec<String>,
}

impl Modifiers {
    /// Reads the table; entries of other layouts are ignored.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let mut table = Self::default();
        properties(bytes, |property| {
            if property.key == SKILL_NAMES && matches!(property.kind, ASCII | UTF16) {
                table.skills =
                    crate::audio_layers::strings(property.kind, property.length, property.bytes)?;
            } else if property.kind == UNSIGNED && property.flags == 0x009C && property.length != 0
            {
                let mut value = Reader(property.bytes);
                let mut keys = Vec::with_capacity(property.length);
                for _ in 0..property.length {
                    keys.push(u32::from_be_bytes(value.array()?));
                }
                table.lists.insert(property.key, keys);
            }
            Ok(())
        })?;
        Ok(table)
    }

    /// The modifier keys for an ASCII event name: the list of the complete
    /// name, else that of the prefix through its first underscore.
    pub fn keys(&self, name: &str) -> Option<&[u32]> {
        self.lists
            .get(&name_hash(name))
            .or_else(|| {
                let split = name.find('_')?;
                self.lists.get(&name_hash(&name[..=split]))
            })
            .map(Vec::as_slice)
    }

    /// The skill whose modifier has the key.
    pub fn skill(&self, key: u32) -> Option<&str> {
        self.skills
            .iter()
            .find(|skill| name_hash(skill) == key)
            .map(String::as_str)
    }
}

/// Checks whether the installed modifiers table can change the given ASCII event name.
///
/// The mixer tests the complete name, then the prefix through its first underscore.
pub fn has_modifier(bytes: &[u8], name: &str) -> Result<bool, Error> {
    Ok(Modifiers::parse(bytes)?.keys(name).is_some())
}

pub(crate) struct Property<'a> {
    pub(crate) key: u32,
    pub(crate) kind: u16,
    pub(crate) flags: u16,
    pub(crate) length: usize,
    pub(crate) bytes: &'a [u8],
}

pub(crate) fn properties<'a>(
    bytes: &'a [u8],
    mut visit: impl FnMut(Property<'a>) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut reader = Reader(bytes);
    let count = u32::from_be_bytes(reader.array()?);
    for _ in 0..count {
        let key = u32::from_be_bytes(reader.array()?);
        let kind = u16::from_be_bytes(reader.array()?);
        let flags = u16::from_be_bytes(reader.array()?);
        let layout = || Error::Layout { key, kind, flags };
        let item_size = match (kind, flags) {
            (1, 0) => 1,
            (0x0009, 0) | (UNSIGNED | FLOAT, 0 | 0x009C) => 4,
            (ASCII | UTF16, 0x001D | 0x009C) | (REFERENCE, 0x001C | 0x009C) => 16,
            _ => return Err(layout()),
        };
        let length = if flags == 0 {
            1
        } else {
            let count = u32::from_be_bytes(reader.array()?) as usize;
            if u32::from_be_bytes(reader.array()?) as usize != item_size {
                return Err(layout());
            }
            count
        };
        let bytes = if matches!(kind, ASCII | UTF16) {
            let unit = if kind == UTF16 { 2 } else { 1 };
            let start = reader.0;
            for _ in 0..length {
                let units = u32::from_be_bytes(reader.array()?) as usize;
                reader.take(units.checked_mul(unit).ok_or_else(layout)?)?;
            }
            &start[..start.len() - reader.0.len()]
        } else {
            reader.take(length.checked_mul(item_size).ok_or_else(layout)?)?
        };
        visit(Property {
            key,
            kind,
            flags,
            length,
            bytes,
        })?;
    }
    if !reader.0.is_empty() {
        return Err(Error::Trailing);
    }
    Ok(())
}

pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);

impl<'a> Reader<'a> {
    pub(crate) fn take(&mut self, length: usize) -> Result<&'a [u8], Error> {
        let (value, tail) = self.0.split_at_checked(length).ok_or(Error::Truncated)?;
        self.0 = tail;
        Ok(value)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        self.take(N)?.try_into().map_err(|_| Error::Truncated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_the_pool_catalog_key() {
        let key = event_key("pool_water_loop");
        assert_eq!(
            key,
            Tgi {
                type_id: AUDT,
                group: AUDIO_GROUP,
                instance: 0x59EC_B820_F7E2_C900,
            }
        );
        assert_eq!(event_key("Pool_Water_Loop"), key);
    }

    #[test]
    fn matches_full_or_prefixed_modifier_keys() {
        let make_table = |key: u32| {
            let mut bytes = 1u32.to_be_bytes().to_vec();
            bytes.extend(key.to_be_bytes());
            bytes.extend(UNSIGNED.to_be_bytes());
            bytes.extend(0x009Cu16.to_be_bytes());
            bytes.extend(1u32.to_be_bytes());
            bytes.extend(4u32.to_be_bytes());
            bytes.extend(0x1234_5678u32.to_be_bytes());
            bytes
        };
        assert!(has_modifier(&make_table(0xD34E_26E0), "Pool_Water_Loop").unwrap());
        assert!(has_modifier(&make_table(0x97C5_F3EA), "pool_other").unwrap());
        assert!(!has_modifier(&make_table(0x97C5_F3EA), "pool").unwrap());
        assert!(matches!(has_modifier(&[0], "pool"), Err(Error::Truncated)));
    }

    #[test]
    fn reads_distance_curves_and_inherits_them_whole() {
        let mut bytes = 1u32.to_be_bytes().to_vec();
        bytes.extend(LOWPASS_CURVE.to_be_bytes());
        bytes.extend(FLOAT.to_be_bytes());
        bytes.extend(0x009Cu16.to_be_bytes());
        bytes.extend(4u32.to_be_bytes());
        bytes.extend(4u32.to_be_bytes());
        for value in [0f32, 23_000., 25., 1_000.] {
            bytes.extend(value.to_be_bytes());
        }
        let mut child = Tuning::default();
        child.inherit(parse(&bytes).unwrap());
        assert_eq!(child.lowpass_curve, Some(vec![0., 23_000., 25., 1_000.]));
        assert_eq!(child.highpass_curve, None);
        bytes[8..10].copy_from_slice(&0u16.to_be_bytes());
        assert!(matches!(parse(&bytes), Err(Error::Layout { .. })));
    }

    #[test]
    fn primitives_find_their_curves_anywhere_in_the_chain() {
        let curve_key = crate::audio_layers::name_hash("distancecurve");
        let mut parent = 1u32.to_be_bytes().to_vec();
        parent.extend(curve_key.to_be_bytes());
        parent.extend(FLOAT.to_be_bytes());
        parent.extend(0x009Cu16.to_be_bytes());
        parent.extend(4u32.to_be_bytes());
        parent.extend(4u32.to_be_bytes());
        for value in [0f32, 0., 1., 1.] {
            parent.extend(value.to_be_bytes());
        }
        let names = ["gain:zoomlevel:distancecurve", "gain:pond:pondcurve"];
        let data: Vec<u8> = names
            .iter()
            .flat_map(|name| {
                let mut entry = (name.len() as u32).to_be_bytes().to_vec();
                entry.extend(name.as_bytes());
                entry
            })
            .collect();
        let mut child = 1u32.to_be_bytes().to_vec();
        child.extend(PRIMITIVES.to_be_bytes());
        child.extend(ASCII.to_be_bytes());
        child.extend(0x009Cu16.to_be_bytes());
        child.extend(2u32.to_be_bytes());
        child.extend(16u32.to_be_bytes());
        child.extend(data);
        let mut tuning = parse(&child).unwrap();
        tuning.inherit(parse(&parent).unwrap());
        // The pond curve is in neither record, so its primitive is dropped.
        let primitives = tuning.resolved_primitives();
        assert_eq!(primitives.len(), 1);
        assert_eq!(primitives[0].target, crate::audio_layers::name_hash("gain"));
        assert_eq!(primitives[0].input, "zoomlevel");
        assert_eq!(primitives[0].curve, Some(vec![0., 0., 1., 1.]));
    }

    #[test]
    fn reads_samples_as_a_list_or_as_a_single_key() {
        let sample = |flags: u16, count: u32| {
            let mut bytes = 1u32.to_be_bytes().to_vec();
            bytes.extend(SAMPLES.to_be_bytes());
            bytes.extend(REFERENCE.to_be_bytes());
            bytes.extend(flags.to_be_bytes());
            bytes.extend(count.to_be_bytes());
            bytes.extend(16u32.to_be_bytes());
            for _ in 0..count {
                bytes.extend(0x77u64.to_le_bytes());
                bytes.extend(u32::MAX.to_le_bytes());
                bytes.extend(0x5800_0000u32.to_le_bytes());
            }
            bytes
        };
        let key = Tgi {
            type_id: u32::MAX,
            group: 0x5800_0000,
            instance: 0x77,
        };
        assert_eq!(parse(&sample(0x009C, 1)).unwrap().samples, Some(vec![key]));
        assert_eq!(
            parse(&sample(0x009C, 2)).unwrap().samples,
            Some(vec![key, key])
        );
        // The single-key form, as the parent property is written.
        assert_eq!(parse(&sample(0x001C, 1)).unwrap().samples, Some(vec![key]));
        // Its layout with more items is not known.
        assert!(parse(&sample(0x001C, 2)).is_err());
    }

    #[test]
    fn parses_named_scalars_and_the_little_endian_parent_key() {
        let mut bytes = 2u32.to_be_bytes().to_vec();
        bytes.extend(GAIN.to_be_bytes());
        bytes.extend(FLOAT.to_be_bytes());
        bytes.extend(0u16.to_be_bytes());
        bytes.extend(0.75f32.to_be_bytes());
        bytes.extend(PARENT.to_be_bytes());
        bytes.extend(REFERENCE.to_be_bytes());
        bytes.extend(0x001Cu16.to_be_bytes());
        bytes.extend(1u32.to_be_bytes());
        bytes.extend(16u32.to_be_bytes());
        bytes.extend(0x0123_4567_89AB_CDEFu64.to_le_bytes());
        bytes.extend(u32::MAX.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        let tuning = parse(&bytes).unwrap();
        assert_eq!(tuning.gain, Some(0.75));
        assert_eq!(
            tuning.parent,
            Some(Tgi {
                type_id: PROPERTY_SET,
                group: AUDIO_GROUP,
                instance: 0x0123_4567_89AB_CDEF,
            })
        );
        assert!(matches!(
            parse(&bytes[..bytes.len() - 1]),
            Err(Error::Truncated)
        ));
        assert!(matches!(parse(&[0]), Err(Error::Truncated)));
    }

    #[test]
    fn reads_voice_limits_and_skips_other_value_types() {
        let scalar = |bytes: &mut Vec<u8>, key: u32, kind: u16, value: &[u8]| {
            bytes.extend(key.to_be_bytes());
            bytes.extend(kind.to_be_bytes());
            bytes.extend(0u16.to_be_bytes());
            bytes.extend(value);
        };
        // The FNV-1 names the voice looks these properties up by.
        let name = |text: &str| {
            text.bytes().fold(0x811C_9DC5_u32, |hash, byte| {
                hash.wrapping_mul(0x0100_0193) ^ u32::from(byte)
            })
        };
        assert_eq!(name("polyphony"), POLYPHONY);
        assert_eq!(name("polyphonymode"), POLYPHONY_MODE);
        assert_eq!(name("isvirtual"), IS_VIRTUAL);
        assert_eq!(name("block"), POLYPHONY_BLOCK);
        assert_eq!(name("steal"), POLYPHONY_STEAL);

        let mut bytes = 3u32.to_be_bytes().to_vec();
        scalar(&mut bytes, POLYPHONY, UNSIGNED, &4u32.to_be_bytes());
        scalar(
            &mut bytes,
            POLYPHONY_MODE,
            UNSIGNED,
            &POLYPHONY_STEAL.to_be_bytes(),
        );
        scalar(&mut bytes, IS_VIRTUAL, 1, &[1]);
        let tuning = parse(&bytes).unwrap();
        assert_eq!(tuning.polyphony, Some(4));
        assert_eq!(tuning.polyphony_mode, Some(POLYPHONY_STEAL));
        assert_eq!(tuning.is_virtual, Some(true));

        // A float count and a reference mode are not read as unsigned values.
        let mut bytes = 2u32.to_be_bytes().to_vec();
        scalar(&mut bytes, POLYPHONY, FLOAT, &1f32.to_be_bytes());
        bytes.extend(POLYPHONY_MODE.to_be_bytes());
        bytes.extend(REFERENCE.to_be_bytes());
        bytes.extend(0x001Cu16.to_be_bytes());
        bytes.extend(1u32.to_be_bytes());
        bytes.extend(16u32.to_be_bytes());
        bytes.extend([0x11; 16]);
        let mut child = parse(&bytes).unwrap();
        assert_eq!((child.polyphony, child.polyphony_mode), (None, None));
        child.inherit(tuning);
        assert_eq!(child.polyphony, Some(4));
        assert_eq!(child.polyphony_mode, Some(POLYPHONY_STEAL));
        assert_eq!(child.is_virtual, Some(true));

        let mut bytes = 1u32.to_be_bytes().to_vec();
        scalar(&mut bytes, IS_VIRTUAL, FLOAT, &1f32.to_be_bytes());
        assert!(matches!(parse(&bytes), Err(Error::Layout { .. })));
    }

    #[test]
    fn reads_sound_types_and_their_limit_table() {
        let name = |text: &str| {
            text.bytes().fold(0x811C_9DC5_u32, |hash, byte| {
                hash.wrapping_mul(0x0100_0193) ^ u32::from(byte)
            })
        };
        assert_eq!(name("soundtype"), SOUND_TYPE);
        for (index, type_name) in [
            (0, "default"),
            (1, "ambience"),
            (2, "footstep"),
            (3, "music"),
            (4, "sting"),
            (6, "vox"),
        ] {
            assert_eq!(SOUND_TYPES[index], name(type_name));
            assert_eq!(sound_type_index(Some(name(type_name))), index);
        }
        assert_eq!(sound_type_index(None), 0);
        assert_eq!(sound_type_index(Some(0x1234)), 0);

        let mut bytes = 1u32.to_be_bytes().to_vec();
        bytes.extend(SOUND_TYPE.to_be_bytes());
        bytes.extend(UNSIGNED.to_be_bytes());
        bytes.extend(0u16.to_be_bytes());
        bytes.extend(SOUND_TYPES[2].to_be_bytes());
        assert_eq!(parse(&bytes).unwrap().sound_type, Some(SOUND_TYPES[2]));

        let array = |bytes: &mut Vec<u8>, key: u32, values: &[u32]| {
            bytes.extend(key.to_be_bytes());
            bytes.extend(UNSIGNED.to_be_bytes());
            bytes.extend(0x009Cu16.to_be_bytes());
            bytes.extend((values.len() as u32).to_be_bytes());
            bytes.extend(4u32.to_be_bytes());
            for value in values {
                bytes.extend(value.to_be_bytes());
            }
        };
        let mut table = 3u32.to_be_bytes().to_vec();
        array(&mut table, SOUND_TYPES[2], &[2, 4, 10]);
        array(&mut table, SOUND_TYPES[4], &[1, 1]);
        array(&mut table, 0x1234_5678, &[9, 9, 9]);
        let limits = sound_type_limits(&table).unwrap();
        assert_eq!(limits[2], Some([2, 4, 10]));
        assert_eq!(limits[4], None);
        assert_eq!(limits.iter().flatten().count(), 1);
    }
    #[test]
    fn reads_and_inherits_mix_groups() {
        let name = |text: &str| {
            text.bytes().fold(0x811C_9DC5_u32, |hash, byte| {
                hash.wrapping_mul(0x0100_0193) ^ u32::from(byte)
            })
        };
        assert_eq!(name("groups"), GROUPS);
        let mut bytes = 1u32.to_be_bytes().to_vec();
        bytes.extend(GROUPS.to_be_bytes());
        bytes.extend(UNSIGNED.to_be_bytes());
        bytes.extend(0x009Cu16.to_be_bytes());
        bytes.extend(2u32.to_be_bytes());
        bytes.extend(4u32.to_be_bytes());
        bytes.extend(name("sfx").to_be_bytes());
        bytes.extend(name("gamepause").to_be_bytes());
        let parent = parse(&bytes).unwrap();
        assert_eq!(parent.groups, Some(vec![0x1770_5D3E, 0x280A_A52F]));

        let mut child = Tuning::default();
        child.inherit(parent);
        assert_eq!(child.groups, Some(vec![0x1770_5D3E, 0x280A_A52F]));
    }
    #[test]
    fn reads_modifier_lists_and_skill_names() {
        assert_eq!(name_hash("vox"), SIM_MODIFIER);
        assert_eq!(name_hash("objectquality"), QUALITY_MODIFIER);
        assert_eq!(name_hash("vo_"), 0x2068_1CF3);
        let mut bytes = 2u32.to_be_bytes().to_vec();
        bytes.extend(name_hash("vo_").to_be_bytes());
        bytes.extend(UNSIGNED.to_be_bytes());
        bytes.extend(0x009Cu16.to_be_bytes());
        bytes.extend(2u32.to_be_bytes());
        bytes.extend(4u32.to_be_bytes());
        bytes.extend(SIM_MODIFIER.to_be_bytes());
        bytes.extend(name_hash("guitar").to_be_bytes());
        bytes.extend(SKILL_NAMES.to_be_bytes());
        bytes.extend(UTF16.to_be_bytes());
        bytes.extend(0x009Cu16.to_be_bytes());
        bytes.extend(1u32.to_be_bytes());
        bytes.extend(16u32.to_be_bytes());
        bytes.extend(6u32.to_be_bytes());
        for unit in "guitar".encode_utf16() {
            bytes.extend(unit.to_le_bytes());
        }
        let table = Modifiers::parse(&bytes).unwrap();
        assert_eq!(
            table.keys("VO_Sim_Laugh"),
            Some(&[SIM_MODIFIER, 0xC0B1_2CD3][..])
        );
        assert_eq!(table.keys("vox_laugh"), None);
        assert_eq!(table.skill(0xC0B1_2CD3), Some("guitar"));
        assert_eq!(table.skill(SIM_MODIFIER), None);
        assert!(has_modifier(&bytes, "vo_hello").unwrap());
    }
    #[test]
    fn reads_pitch_and_the_mummy_cutoff_as_floats_only() {
        let float = |bytes: &mut Vec<u8>, key: u32, value: f32| {
            bytes.extend(key.to_be_bytes());
            bytes.extend(FLOAT.to_be_bytes());
            bytes.extend(0u16.to_be_bytes());
            bytes.extend(value.to_be_bytes());
        };
        let mut bytes = 3u32.to_be_bytes().to_vec();
        float(&mut bytes, PITCH, 1.5);
        float(&mut bytes, MUMMY_LOWPASS, 1500.);
        bytes.extend(0x1234_5678u32.to_be_bytes());
        bytes.extend(UNSIGNED.to_be_bytes());
        bytes.extend(0u16.to_be_bytes());
        bytes.extend(7u32.to_be_bytes());
        let tuning = parse(&bytes).unwrap();
        assert_eq!(tuning.pitch, Some(1.5));
        assert_eq!(tuning.mummy_lowpass, Some(1500.));

        let mut bytes = 1u32.to_be_bytes().to_vec();
        bytes.extend(PITCH.to_be_bytes());
        bytes.extend(UNSIGNED.to_be_bytes());
        bytes.extend(0u16.to_be_bytes());
        bytes.extend(2u32.to_be_bytes());
        assert_eq!(parse(&bytes).unwrap().pitch, None);
    }
}
