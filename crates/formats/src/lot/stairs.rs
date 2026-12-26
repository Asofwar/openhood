use std::collections::BTreeMap;

use super::{finite_float, Error, Reader};

/// Build/Buy modular staircase records for a lot.
pub const MODULAR_STAIRS_TYPE: u32 = 0x04a0_9283;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModularStairPoint {
    pub x: f32,
    pub z: f32,
    pub level: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModularStairPlacement {
    /// Build/Buy's lot-local staircase identifier.
    pub id: u32,
    /// Object GUID used by ScriptCore.
    pub owner: u64,
    pub orientation: u32,
    pub from: ModularStairPoint,
    pub to: ModularStairPoint,
    /// Entry in the separate stair-state table. Clearing a state erases its entry.
    pub state: Option<bool>,
}

impl ModularStairPlacement {
    /// Tests the stock setter's two early-outs against the saved state map.
    pub fn change_state_is_noop(&self, enabled: bool) -> bool {
        if enabled {
            self.state == Some(true)
        } else {
            self.state.is_none()
        }
    }
}

fn point(input: &mut Reader<'_>) -> Result<ModularStairPoint, Error> {
    Ok(ModularStairPoint {
        x: finite_float(input, "modular stair x")?,
        z: finite_float(input, "modular stair z")?,
        level: i32::from_le_bytes(input.array()?),
    })
}

/// Reads modular stairs in the saved-lot layout with 16-bit resource key ordinals.
pub fn parse_modular_stairs(bytes: &[u8]) -> Result<Vec<ModularStairPlacement>, Error> {
    Ok(parse_modular_stair_groups(bytes)?
        .into_iter()
        .map(|group| group.placement)
        .collect())
}

/// Ordinals in the lot key table shared with the building compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModularStyle {
    pub catalog: u16,
    /// Diffuse, specular and preset ordinals in versions five and six.
    pub finishes: Option<[u16; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModularRailing {
    pub id: u32,
    pub style: ModularStyle,
    pub anchor: [f32; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModularStairGroup {
    pub placement: ModularStairPlacement,
    pub style: ModularStyle,
    pub railings: Vec<ModularRailing>,
}

fn style(input: &mut Reader<'_>, version: u32) -> Result<ModularStyle, Error> {
    let catalog = u16::from_le_bytes(input.array()?);
    let finishes = if version >= 5 {
        Some([
            u16::from_le_bytes(input.array()?),
            u16::from_le_bytes(input.array()?),
            u16::from_le_bytes(input.array()?),
        ])
    } else {
        None
    };
    Ok(ModularStyle { catalog, finishes })
}

/// Reads the flights and their independently styled railings in saved order.
pub fn parse_modular_stair_groups(bytes: &[u8]) -> Result<Vec<ModularStairGroup>, Error> {
    let mut input = Reader::new(bytes, "modular stairs");
    let version = input.word()?;
    if !(3..=6).contains(&version) {
        return Err(Error::Version {
            kind: "modular stairs",
            version,
        });
    }
    let count = input.count()?;
    let mut stairs = Vec::new();
    for _ in 0..count {
        let id = input.word()?;
        let stair_style = style(&mut input, version)?;
        let owner = u64::from_le_bytes(input.array()?);
        let orientation = input.word()?;
        let from = point(&mut input)?;
        let to = point(&mut input)?;
        let count = input.count()?;
        let mut railings = Vec::new();
        for _ in 0..count {
            railings.push(ModularRailing {
                id: input.word()?,
                style: style(&mut input, version)?,
                anchor: [
                    finite_float(&mut input, "modular railing x")?,
                    finite_float(&mut input, "modular railing z")?,
                ],
            });
        }
        stairs.push(ModularStairGroup {
            placement: ModularStairPlacement {
                id,
                owner,
                orientation,
                from,
                to,
                state: None,
            },
            style: stair_style,
            railings,
        });
    }
    if version >= 4 {
        let count = input.count()?;
        let mut states = BTreeMap::new();
        for _ in 0..count {
            let id = input.word()?;
            let state = version < 6 || input.array::<1>()?[0] != 0;
            if states.insert(id, state).is_some() {
                return Err(Error::Invalid("duplicate modular stair state"));
            }
        }
        for stair in &mut stairs {
            stair.placement.state = states.get(&stair.placement.id).copied();
        }
    }
    if !input.remaining().is_empty() {
        return Err(Error::Invalid("trailing modular stair data"));
    }
    Ok(stairs)
}

/// The same stairs on another lot: `owner` names the objects there and `place`
/// moves a point of the old lot. A flight keeps its direction towards the move.
pub fn move_modular_stairs(
    bytes: &[u8],
    owner: impl Fn(u64) -> Option<u64>,
    place: impl Fn([f32; 2]) -> [f32; 2],
) -> Result<Vec<u8>, Error> {
    const UNKNOWN: Error = Error::Invalid("modular stair without an object");
    let groups = parse_modular_stair_groups(bytes)?;
    let style = match u32::from_le_bytes(Reader::new(bytes, "modular stairs").array()?) {
        5.. => 8,
        _ => 2,
    };
    let base = place([0.; 2]);
    let mut out = bytes.to_vec();
    let mut put = |at: usize, value: &[u8]| out[at..at + value.len()].copy_from_slice(value);
    // The parser has checked the length of every record.
    let mut at = 8;
    for group in &groups {
        let stair = &group.placement;
        let owner = owner(stair.owner).ok_or(UNKNOWN)?;
        // The directions go by eighths of a turn: 0 is -Z, 2 is -X, 4 is +Z.
        let ahead = match stair.orientation {
            0 => [0., -1.],
            2 => [-1., 0.],
            4 => [0., 1.],
            6 => [1., 0.],
            _ => return Err(Error::Invalid("modular stair orientation")),
        };
        let ahead = place(ahead);
        let orientation: u32 = match [ahead[0] - base[0], ahead[1] - base[1]] {
            [_, z] if z < -0.5 => 0,
            [x, _] if x < -0.5 => 2,
            [_, z] if z > 0.5 => 4,
            _ => 6,
        };
        at += 4 + style;
        put(at, &owner.to_le_bytes());
        put(at + 8, &orientation.to_le_bytes());
        at += 12;
        for end in [stair.from, stair.to] {
            let [x, z] = place([end.x, end.z]);
            put(at, &x.to_le_bytes());
            put(at + 4, &z.to_le_bytes());
            at += 12;
        }
        at += 4;
        for railing in &group.railings {
            at += 4 + style;
            let [x, z] = place(railing.anchor);
            put(at, &x.to_le_bytes());
            put(at + 4, &z.to_le_bytes());
            at += 8;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stairs_move_with_their_objects_and_turn_with_the_lot() -> Result<(), Error> {
        for (version, style) in [(4u32, 2usize), (6, 8)] {
            let mut bytes: Vec<_> = [version, 1, 21].map(u32::to_le_bytes).concat();
            bytes.extend(vec![7; style]);
            bytes.extend(123u64.to_le_bytes());
            bytes.extend(0u32.to_le_bytes());
            for (x, z, level) in [(2f32, 9f32, 1i32), (3., 5., 0)] {
                bytes.extend(x.to_le_bytes());
                bytes.extend(z.to_le_bytes());
                bytes.extend(level.to_le_bytes());
            }
            bytes.extend(1u32.to_le_bytes());
            bytes.extend(4u32.to_le_bytes());
            bytes.extend(vec![8; style]);
            bytes.extend([2f32, 9.].map(f32::to_le_bytes).concat());
            bytes.extend(0u32.to_le_bytes());

            // A quarter of a turn on a lot that is ten metres deep.
            let place = |[x, z]: [f32; 2]| [z, 10. - x];
            let moved = move_modular_stairs(&bytes, |id| (id == 123).then_some(9), place)?;
            let old = &parse_modular_stair_groups(&bytes)?[0];
            let new = &parse_modular_stair_groups(&moved)?[0];
            assert_eq!((new.placement.owner, new.placement.orientation), (9, 2));
            assert_eq!([new.placement.from.x, new.placement.from.z], [9., 8.]);
            assert_eq!([new.placement.to.x, new.placement.to.z], [5., 7.]);
            assert_eq!(new.placement.from.level, 1);
            assert_eq!(new.railings[0].anchor, [9., 8.]);
            assert_eq!(
                (new.style, new.railings[0].style),
                (old.style, old.railings[0].style)
            );
            assert!(move_modular_stairs(&bytes, |_| None, place).is_err());
        }
        Ok(())
    }

    #[test]
    fn version_three_keeps_the_catalog_ordinal_without_saved_finishes() {
        let mut bytes: Vec<_> = [3u32, 1, 21]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        bytes.extend(19u16.to_le_bytes());
        bytes.extend(123u64.to_le_bytes());
        bytes.extend([0; 28]);
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(77u32.to_le_bytes());
        bytes.extend(38u16.to_le_bytes());
        bytes.extend([0; 8]);
        let group = parse_modular_stair_groups(&bytes).unwrap().remove(0);
        assert_eq!(group.style.catalog, 19);
        assert_eq!(group.style.finishes, None);
        assert_eq!(group.railings[0].style.catalog, 38);
        assert_eq!(group.railings[0].style.finishes, None);
        assert_eq!(group.placement.owner, 123);
        assert_eq!(group.placement.state, None);
    }

    #[test]
    fn reads_modular_stair_style_state_and_rejects_truncated_railings() {
        let mut bytes = Vec::new();
        for word in [6u32, 1, 42] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend([7u16, 3, 5, 9].into_iter().flat_map(u16::to_le_bytes));
        bytes.extend(123u64.to_le_bytes());
        bytes.extend(4u32.to_le_bytes());
        bytes.extend([0; 24]); // start and end
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(99u32.to_le_bytes());
        bytes.extend([8u16, 4, 6, 10].into_iter().flat_map(u16::to_le_bytes));
        bytes.extend([3.5f32, 7.].into_iter().flat_map(f32::to_le_bytes));
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(42u32.to_le_bytes());
        bytes.push(0);
        let placements = parse_modular_stairs(&bytes).unwrap();
        let groups = parse_modular_stair_groups(&bytes).unwrap();
        assert_eq!(groups[0].placement, placements[0]);
        assert_eq!(groups[0].style.catalog, 7);
        assert_eq!(groups[0].style.finishes, Some([3, 5, 9]));
        let railing = groups[0].railings[0];
        assert_eq!(railing.id, 99);
        assert_eq!(railing.style.catalog, 8);
        assert_eq!(railing.style.finishes, Some([4, 6, 10]));
        assert_eq!(railing.anchor, [3.5, 7.]);
        assert_eq!(placements.len(), 1);
        assert_eq!(placements[0].owner, 123);
        assert_eq!(placements[0].orientation, 4);
        assert_eq!(placements[0].state, Some(false));
        let mut stair = placements[0];
        assert!(!stair.change_state_is_noop(false));
        assert!(!stair.change_state_is_noop(true));
        stair.state = Some(true);
        assert!(stair.change_state_is_noop(true));
        assert!(!stair.change_state_is_noop(false));
        stair.state = None;
        assert!(stair.change_state_is_noop(false));
        assert!(!stair.change_state_is_noop(true));
        for end in [6, 24, 54, 65, bytes.len() - 1] {
            assert!(parse_modular_stairs(&bytes[..end]).is_err());
        }
    }

    #[test]
    #[ignore = "requires the Aurora Skies P01 saved world"]
    fn reads_modular_stairs_in_saved_lots() {
        let path =
            std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("set OPENHOOD_TEST_SAVE_WORLD");
        let package = oh_dbpf::Package::open(path).unwrap();
        let mut found = 0;
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == MODULAR_STAIRS_TYPE)
        {
            let stairs = parse_modular_stairs(&package.read(entry).unwrap())
                .unwrap_or_else(|error| panic!("{}: {error}", entry.tgi));
            for stair in stairs
                .into_iter()
                .filter(|row| row.owner == 0x59e7_0050_90af_c0c0)
            {
                assert_eq!(entry.tgi.instance, 0xae66_0050_4969_0a80);
                assert_eq!(stair.orientation, 0);
                assert_eq!(
                    stair.from,
                    ModularStairPoint {
                        x: 14.,
                        z: 34.,
                        level: 0
                    }
                );
                assert_eq!(
                    stair.to,
                    ModularStairPoint {
                        x: 14.25,
                        z: 32.,
                        level: 0
                    }
                );
                assert_eq!(stair.state, None);
                found += 1;
            }
        }
        assert_eq!(found, 1);
    }
}
