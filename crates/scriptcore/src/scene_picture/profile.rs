//! The capture effects use two independent sets of eligible resources.
//! Read names, skill ranges, ramp indices and blend controls from the
//! installed image as data. No address is ever called or dereferenced.
use crate::installed_image::{installed_file, section, section_extent, ImageSection, Section};
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Clone, Copy)]
struct Choice {
    mask: u32,
    low: u32,
    high: u32,
}

impl Choice {
    fn accepts(self, style: u32, skill: u32) -> bool {
        let bit = match style {
            2..=8 => style - 1,
            15 => 8,
            _ => 0,
        };
        self.mask & (1 << bit) != 0 && (self.low..=self.high).contains(&skill)
    }
}

struct Recipe {
    choice: Choice,
    indices: [usize; 4],
    controls: [f32; 4],
}

struct Profile {
    distortions: Vec<(Choice, String)>,
    ramps: Vec<String>,
    recipes: Vec<Recipe>,
}

pub(super) struct Selected {
    pub(super) distortion: &'static str,
    pub(super) ramps: [&'static str; 4],
    pub(super) controls: [f32; 4],
}

fn choose<T>(options: impl Iterator<Item = T>, seed: u32) -> Option<T> {
    let list: Vec<_> = options.collect();
    let index = (u64::from(seed) * list.len() as u64) >> 32;
    list.into_iter().nth(index as usize)
}

pub(super) fn select(style: u32, skill: u32, seed: u64) -> Option<Selected> {
    static PROFILE: OnceLock<Profile> = OnceLock::new();
    let profile = if let Some(profile) = PROFILE.get() {
        profile
    } else {
        let parsed = Profile::read()?;
        PROFILE.get_or_init(|| parsed)
    };
    let (.., distortion) = choose(
        profile
            .distortions
            .iter()
            .filter(|(choice, _)| choice.accepts(style, skill)),
        seed as u32,
    )?;
    let recipe = choose(
        profile
            .recipes
            .iter()
            .filter(|recipe| recipe.choice.accepts(style, skill)),
        (seed >> 32) as u32,
    )?;
    Some(Selected {
        distortion,
        ramps: recipe.indices.map(|index| profile.ramps[index].as_str()),
        controls: recipe.controls,
    })
}

fn number(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..)?.get(..4)?.try_into().ok()?,
    ))
}

struct Constants {
    data: ImageSection,
    extent: u32,
    names: ImageSection,
}

impl Constants {
    fn scalar(&self, address: u32) -> Option<u32> {
        let offset = address.checked_sub(self.data.address)?;
        if offset.checked_add(4)? > self.extent {
            return None;
        }
        if offset as usize >= self.data.bytes.len() {
            return Some(0);
        }
        number(&self.data.bytes, offset as usize)
    }

    fn float(&self, address: u32) -> Option<f32> {
        let offset = address.checked_sub(self.names.address)?;
        let value = f32::from_bits(number(&self.names.bytes, offset as usize)?);
        value.is_finite().then_some(value)
    }

    // A resource constructor takes a static UTF-16 name. The order in
    // the table of literals need not equal the order of material slots.
    fn labels(&self, text: &[u8]) -> BTreeMap<usize, String> {
        let mut names = BTreeMap::new();
        let bytes = &self.names.bytes;
        for offset in (0..bytes.len()).step_by(2) {
            let value = &bytes[offset..];
            if !value.starts_with(b"S\0c\0r\0") {
                continue;
            }
            let name: Vec<u16> = value
                .chunks_exact(2)
                .take(96)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .take_while(|&unit| unit != 0)
                .collect();
            let Ok(name) = String::from_utf16(&name) else {
                continue;
            };
            if name.starts_with("ScreenGrabFilter_") || name.starts_with("ScreenGrabRamp_") {
                names.insert(self.names.address + offset as u32, name);
            }
        }
        let mut refs = BTreeMap::new();
        for (at, op) in text.windows(5).enumerate() {
            if op[0] == 0x68 {
                if let Some(name) = number(op, 1).and_then(|address| names.get(&address)) {
                    refs.insert(at, name.clone());
                }
            }
        }
        refs
    }
}

impl Profile {
    fn read() -> Option<Self> {
        let mut file = installed_file().ok()?;
        let (data, extent) = section_extent(&mut file, Section::Data).ok()?;
        let constants = Constants {
            data,
            extent,
            names: section(&mut file, Section::ReadOnly).ok()?,
        };
        let code = section(&mut file, Section::Text).ok()?.bytes;
        let labels: Vec<_> = constants.labels(&code).into_iter().collect();
        let mut slots = BTreeMap::new();
        let mut distortions = Vec::new();
        for (i, (at, name)) in labels.iter().enumerate() {
            let end = labels
                .get(i + 1)
                .map_or(*at + 320, |(next, _)| *next)
                .min(*at + 320);
            let record = code.get(at + 5..end)?;
            if name.starts_with("ScreenGrabRamp_") {
                if slots.insert(ramp_slot(record)?, name.clone()).is_some() {
                    return None;
                }
            } else {
                distortions.push((filter_choice(record, &constants)?, name.clone()));
            }
        }
        let ramps: Vec<_> = slots.into_values().collect();
        if ramps.is_empty() || distortions.is_empty() {
            return None;
        }
        let start = labels.last()?.0;
        let tail = code.get(start..)?.get(..8192)?;
        // Each registration constructs a record with four controls and
        // seven scalar arguments. Group by constructor, excluding unrelated
        // call sites that happen to contain float constants.
        let mut groups: BTreeMap<usize, Vec<Recipe>> = BTreeMap::new();
        for (i, &op) in tail.iter().enumerate() {
            if op != 0xd9 {
                continue;
            }
            if let Some((target, recipe)) = decode_recipe(&code, start + i, &constants) {
                if recipe.indices.iter().all(|index| *index < ramps.len()) {
                    groups.entry(target).or_default().push(recipe);
                }
            }
        }
        let mut complete = groups.into_values().filter(|group| {
            (0..=8).all(|bit| group.iter().any(|r| r.choice.mask & (1 << bit) != 0))
        });
        let recipes = complete.next()?;
        if complete.next().is_some() {
            return None;
        }
        Some(Self {
            distortions,
            ramps,
            recipes,
        })
    }
}

/// Get the destination of the first dword of an ITG entry stored after
/// resolving a name. Accept short and long displacements.
fn ramp_slot(record: &[u8]) -> Option<u32> {
    let start = record.iter().position(|&op| op == 0xe8)?.checked_add(5)?;
    for bytes in record.get(start..)?.windows(6) {
        if bytes[0] != 0x89 || bytes[1] & 7 == 4 {
            continue;
        }
        match bytes[1] >> 6 {
            1 => return Some(u32::from(bytes[2])),
            2 => return number(bytes, 2),
            _ => (),
        }
    }
    None
}

/// Recover scalar loads from an absolute variable or an immediate.
fn load(op: &[u8], constants: &Constants) -> Option<(usize, usize, u32)> {
    let code = *op.first()?;
    match code {
        0xa1 => Some((5, 0, constants.scalar(number(op, 1)?)?)),
        0x8b if *op.get(1)? & 0xc7 == 5 => Some((
            6,
            usize::from((op[1] >> 3) & 7),
            constants.scalar(number(op, 2)?)?,
        )),
        0xb8..=0xbf => Some((5, usize::from(code & 7), number(op, 1)?)),
        _ => None,
    }
}

/// The final three consecutive stack fields of the distortion record
/// are its lower and upper skill bounds, then its style mask.
fn filter_choice(record: &[u8], constants: &Constants) -> Option<Choice> {
    let mut regs = [None; 8];
    let mut fields = BTreeMap::new();
    let mut cursor = 0;
    while cursor + 4 <= record.len() {
        let op = &record[cursor..];
        if let Some((size, reg, value)) = load(op, constants) {
            regs[reg] = Some(value);
            cursor += size;
            continue;
        }
        if op[1] & 0xc7 == 0x44 && op[2] == 0x24 && matches!(op[0], 0x89 | 0xc7) {
            let offset = u32::from(op[3]);
            let immediate = op[0] == 0xc7;
            let value = if immediate {
                number(op, 4)
            } else {
                regs[((op[1] >> 3) & 7) as usize]
            };
            fields.insert(offset, value);
            cursor += if immediate { 8 } else { 4 };
            if let Some(mask) = value.filter(|m| immediate && (1..=511).contains(m)) {
                let Some(Some(&low)) = offset
                    .checked_sub(8)
                    .map(|i| fields.get(&i).and_then(Option::as_ref))
                else {
                    continue;
                };
                let Some(Some(&high)) = offset
                    .checked_sub(4)
                    .map(|i| fields.get(&i).and_then(Option::as_ref))
                else {
                    continue;
                };
                if low <= high {
                    return Some(Choice { mask, low, high });
                }
            }
        } else {
            cursor += 1;
        }
    }
    None
}

fn decode_recipe(bytes: &[u8], start: usize, constants: &Constants) -> Option<(usize, Recipe)> {
    let mut floats = Vec::new();
    let mut controls = [None; 4];
    let mut regs = [None; 8];
    let mut args = Vec::new();
    let mut pos = start;
    let mut reserved = false;
    while pos - start < 128 {
        let op = bytes.get(pos..)?;
        let &code = op.first()?;
        if let Some((size, index, val)) = load(op, constants) {
            regs[index] = Some(val);
            pos += size;
            continue;
        }
        let size = match code {
            0xd9 => match *op.get(1)? {
                // x87 loads of zero, one or a bounded read-only float.
                kind @ (0xe8 | 0xee) => {
                    floats.push(if kind == 0xe8 { 1. } else { 0. });
                    2
                }
                5 => {
                    floats.push(constants.float(number(op, 2)?)?);
                    6
                }
                kind if reserved && kind & 0xb7 == 0x14 && *op.get(2)? == 0x24 => {
                    let displacement = if kind & 0x40 != 0 { *op.get(3)? } else { 0 };
                    if displacement % 4 != 0 {
                        return None;
                    }
                    let slot = controls.get_mut(usize::from(displacement / 4))?;
                    *slot = Some(*floats.last()?);
                    if kind & 8 != 0 {
                        floats.pop();
                    }
                    if kind & 0x40 != 0 {
                        4
                    } else {
                        3
                    }
                }
                _ => return None,
            },
            0x83 if *op.get(1)? == 0xec => {
                reserved = *op.get(2)? == 16;
                3
            }
            0x8d => {
                let mode = *op.get(1)?;
                2 + usize::from(mode & 7 == 4)
                    + match mode >> 6 {
                        1 => 1,
                        2 => 4,
                        _ => return None,
                    }
            }
            0x50..=0x57 => {
                if reserved {
                    args.push(regs[usize::from(code & 7)]?);
                }
                1
            }
            0x6a => {
                args.push(u32::from(*op.get(1)?));
                2
            }
            0x68 => {
                args.push(number(op, 1)?);
                5
            }
            0xe8 if args.len() == 7 && floats.is_empty() => {
                let target = (pos + 5).checked_add_signed(number(op, 1)? as i32 as isize)?;
                let choice = Choice {
                    mask: args[6],
                    low: args[1],
                    high: args[0],
                };
                if choice.low > choice.high || !(1..=511).contains(&choice.mask) {
                    return None;
                }
                let controls = [controls[0]?, controls[2]?, controls[1]?, controls[3]?];
                return Some((
                    target,
                    Recipe {
                        choice,
                        indices: [args[5], args[4], args[3], args[2]].map(|i| i as usize),
                        controls,
                    },
                ));
            }
            _ => return None,
        };
        pos += size;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_bounds_are_inclusive_and_style_is_independent() {
        let range = Choice {
            mask: 1 << 5,
            low: 2,
            high: 4,
        };
        assert!(!range.accepts(5, 2));
        assert!(range.accepts(6, 2));
        assert!(range.accepts(6, 4));
        assert!(!range.accepts(6, 5));
    }
}
