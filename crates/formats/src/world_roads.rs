//! The road network of an installed world package.
//!
//! One resource lists the world's stickers, road and sidewalk
//! intersections, road and sidewalk splines, bridges and, from version 12,
//! the texture sets they are drawn with. All objects but the texture sets
//! share one index space that starts at 1 in file order (stickers,
//! intersections, splines, bridges); index 0 means "none". Links and bridges
//! refer to objects by that index.

use thiserror::Error;

/// Resource type of the road network, read at group zero, instance one.
pub const TYPE_ID: u32 = 0x9063_660E;
/// Resource type of the road id groups read with network version 5 and later.
pub const ID_GROUPS_TYPE: u32 = 0x0447_35DD;

/// Every object of the network.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorldRoads {
    pub version: u16,
    pub stickers: Vec<Sticker>,
    pub road_intersections: Vec<Intersection>,
    pub sidewalk_intersections: Vec<Intersection>,
    pub roads: Vec<Spline>,
    pub sidewalks: Vec<Spline>,
    pub bridges: Vec<Bridge>,
    pub texture_sets: Vec<TextureSet>,
}

/// A decal placed on the network.
#[derive(Clone, Debug, PartialEq)]
pub struct Sticker {
    /// World X and Z.
    pub position: [f32; 2],
    /// Rotation in radians.
    pub angle: f32,
    pub texture_set: u16,
    pub flag: bool,
}

/// One link of an intersection or spline: its own arm or end, the linked
/// object's index (from 1) and that object's arm or end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub slot: u8,
    pub object: u16,
    pub other_slot: u8,
}

/// A road or sidewalk intersection.
#[derive(Clone, Debug, PartialEq)]
pub struct Intersection {
    /// World X and Z of the centre.
    pub position: [f32; 2],
    /// Rotation in radians.
    pub angle: f32,
    pub texture_set: u16,
    pub flag: bool,
    pub flag_b: bool,
    pub links: Vec<Link>,
}

/// A road or sidewalk segment: a cubic Bezier curve in the X/Z plane.
#[derive(Clone, Debug, PartialEq)]
pub struct Spline {
    /// The four control points, world X and Z.
    pub points: [[f32; 2]; 4],
    pub texture_set: u16,
    pub flag: bool,
    pub flag_b: bool,
    pub flag_c: bool,
    pub links: Vec<Link>,
}

/// A bridge: the spline that carries it and the object that draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct Bridge {
    /// Index (from 1) of the bridge's spline; 0 before version 13, whose
    /// bridges carry their own spline record instead.
    pub spline: u32,
    /// The bridge's own spline record, before version 13.
    pub embedded: Option<Spline>,
    /// Id of the bridge object.
    pub object: u64,
    pub flag: bool,
}

/// One texture set: a name and seven layers.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureSet {
    pub name: String,
    pub layers: Vec<TextureLayer>,
}

/// One layer of a texture set.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureLayer {
    /// Two resource keys as type, group, instance.
    pub textures: [(u32, u32, u64); 2],
    pub scale: [f32; 2],
    pub names: [String; 2],
}

impl WorldRoads {
    /// Number of indexed objects, so valid indices run from 1 to this.
    pub fn object_count(&self) -> usize {
        self.stickers.len()
            + self.road_intersections.len()
            + self.sidewalk_intersections.len()
            + self.roads.len()
            + self.sidewalks.len()
            + self.bridges.len()
    }

    /// The road or sidewalk spline at an index from 1.
    pub fn spline(&self, index: u32) -> Option<&Spline> {
        let first = 1
            + self.stickers.len()
            + self.road_intersections.len()
            + self.sidewalk_intersections.len();
        let offset = (index as usize).checked_sub(first)?;
        self.roads
            .get(offset)
            .or_else(|| self.sidewalks.get(offset.checked_sub(self.roads.len())?))
    }
}

/// Failure to decode the road network.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum WorldRoadsError {
    #[error("truncated world road network")]
    Truncated,
    #[error("invalid string in world road network")]
    String,
    #[error("world road network has {0} unread bytes")]
    TrailingBytes(usize),
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl Reader<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], WorldRoadsError> {
        let bytes = self
            .bytes
            .get(self.offset..)
            .and_then(|rest| rest.get(..count))
            .ok_or(WorldRoadsError::Truncated)?;
        self.offset += count;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], WorldRoadsError> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    fn u8(&mut self) -> Result<u8, WorldRoadsError> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> Result<bool, WorldRoadsError> {
        Ok(self.u8()? != 0)
    }

    fn u16(&mut self) -> Result<u16, WorldRoadsError> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32, WorldRoadsError> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, WorldRoadsError> {
        self.array().map(u64::from_le_bytes)
    }

    fn f32(&mut self) -> Result<f32, WorldRoadsError> {
        self.array().map(f32::from_le_bytes)
    }

    fn point(&mut self) -> Result<[f32; 2], WorldRoadsError> {
        Ok([self.f32()?, self.f32()?])
    }

    /// A u32 count of UTF-16LE code units and the units.
    fn string(&mut self) -> Result<String, WorldRoadsError> {
        let count = self.u32()? as usize;
        let bytes = self.take(count.checked_mul(2).ok_or(WorldRoadsError::Truncated)?)?;
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16(&units).map_err(|_| WorldRoadsError::String)
    }

    fn links(&mut self) -> Result<Vec<Link>, WorldRoadsError> {
        let count = self.u8()?;
        (0..count)
            .map(|_| {
                Ok(Link {
                    slot: self.u8()?,
                    object: self.u16()?,
                    other_slot: self.u8()?,
                })
            })
            .collect()
    }

    /// Position and angle that lead stickers and intersections, with the
    /// fields older versions add after them.
    fn placement(&mut self, version: u16) -> Result<([f32; 2], f32), WorldRoadsError> {
        let position = self.point()?;
        let angle = self.f32()?;
        if version < 3 {
            self.u32()?;
        }
        if version < 4 {
            self.u8()?;
        }
        Ok((position, angle))
    }

    fn sticker(&mut self, version: u16) -> Result<Sticker, WorldRoadsError> {
        let (position, angle) = self.placement(version)?;
        Ok(Sticker {
            position,
            angle,
            texture_set: if version >= 4 { self.u16()? } else { 0 },
            flag: version >= 7 && self.bool()?,
        })
    }

    fn intersection(&mut self, version: u16) -> Result<Intersection, WorldRoadsError> {
        let (position, angle) = self.placement(version)?;
        let (mut texture_set, mut flag) = (0, false);
        if version >= 4 {
            texture_set = self.u16()?;
            if version < 12 {
                self.take(6)?;
            }
            flag = self.bool()?;
        }
        Ok(Intersection {
            position,
            angle,
            texture_set,
            flag,
            flag_b: version >= 7 && self.bool()?,
            links: self.links()?,
        })
    }

    fn spline(&mut self, version: u16) -> Result<Spline, WorldRoadsError> {
        let points = [self.point()?, self.point()?, self.point()?, self.point()?];
        if version < 3 {
            self.u32()?;
        }
        let (mut texture_set, mut flag) = (0, false);
        if version >= 4 {
            texture_set = self.u16()?;
            if version < 12 {
                self.take(4)?;
            }
            flag = self.bool()?;
        } else {
            let count = usize::from(self.u8()?) + 1;
            self.take(count)?;
        }
        let flag_c = version >= 11 && self.bool()?;
        let flag_b = version >= 7 && self.bool()?;
        Ok(Spline {
            points,
            texture_set,
            flag,
            flag_b,
            flag_c,
            links: self.links()?,
        })
    }

    fn bridge(&mut self, version: u16) -> Result<Bridge, WorldRoadsError> {
        let (spline, embedded) = if version >= 13 {
            (self.u32()?, None)
        } else {
            (0, Some(self.spline(version)?))
        };
        Ok(Bridge {
            spline,
            embedded,
            object: self.u64()?,
            flag: self.bool()?,
        })
    }

    fn texture_set(&mut self) -> Result<TextureSet, WorldRoadsError> {
        let name = self.string()?;
        let layers = (0..7)
            .map(|_| {
                let mut key = || -> Result<(u32, u32, u64), WorldRoadsError> {
                    let (type_id, group) = (self.u32()?, self.u32()?);
                    let low = u64::from(self.u32()?);
                    let high = u64::from(self.u32()?);
                    Ok((type_id, group, high << 32 | low))
                };
                let textures = [key()?, key()?];
                Ok(TextureLayer {
                    textures,
                    scale: self.point()?,
                    names: [self.string()?, self.string()?],
                })
            })
            .collect::<Result<_, WorldRoadsError>>()?;
        Ok(TextureSet { name, layers })
    }
}

/// Reads the network. Header counts are u16: version, stickers, road
/// intersections, sidewalk intersections (version 4 on), roads, sidewalks
/// and bridges (version 8 on). Versions up to 11 end after the bridges; the
/// game ignores whatever follows, so this does too. Version 12 and later add
/// the texture sets and must end with them.
pub fn parse(bytes: &[u8]) -> Result<WorldRoads, WorldRoadsError> {
    let mut reader = Reader { bytes, offset: 0 };
    let version = reader.u16()?;
    let stickers = reader.u16()?;
    let road_intersections = reader.u16()?;
    let sidewalk_intersections = if version >= 4 { reader.u16()? } else { 0 };
    let roads = reader.u16()?;
    let sidewalks = reader.u16()?;
    let bridges = if version >= 8 { reader.u16()? } else { 0 };
    let mut network = WorldRoads {
        version,
        ..WorldRoads::default()
    };
    for _ in 0..stickers {
        network.stickers.push(reader.sticker(version)?);
    }
    for _ in 0..road_intersections {
        network
            .road_intersections
            .push(reader.intersection(version)?);
    }
    for _ in 0..sidewalk_intersections {
        network
            .sidewalk_intersections
            .push(reader.intersection(version)?);
    }
    for _ in 0..roads {
        network.roads.push(reader.spline(version)?);
    }
    for _ in 0..sidewalks {
        network.sidewalks.push(reader.spline(version)?);
    }
    for _ in 0..bridges {
        network.bridges.push(reader.bridge(version)?);
    }
    if version >= 12 {
        let count = reader.u16()?;
        for _ in 0..count {
            network.texture_sets.push(reader.texture_set()?);
        }
        match bytes.len() - reader.offset {
            0 => {}
            left => return Err(WorldRoadsError::TrailingBytes(left)),
        }
    }
    Ok(network)
}

/// One group of road ids: a flag and its ids.
pub type IdGroup = (u32, Vec<u64>);

/// Reads the road id groups: a u32 group count, then per group a u32 flag,
/// a u32 id count and the u64 ids.
pub fn parse_id_groups(bytes: &[u8]) -> Result<Vec<IdGroup>, WorldRoadsError> {
    let mut reader = Reader { bytes, offset: 0 };
    let count = reader.u32()?;
    let mut groups = Vec::new();
    for _ in 0..count {
        let flag = reader.u32()?;
        let ids = reader.u32()? as usize;
        if ids.saturating_mul(8) > bytes.len() - reader.offset {
            return Err(WorldRoadsError::Truncated);
        }
        groups.push((
            flag,
            (0..ids).map(|_| reader.u64()).collect::<Result<_, _>>()?,
        ));
    }
    match bytes.len() - reader.offset {
        0 => Ok(groups),
        left => Err(WorldRoadsError::TrailingBytes(left)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn links(bytes: &mut Vec<u8>, links: &[(u8, u16, u8)]) {
        bytes.push(links.len() as u8);
        for &(slot, object, other) in links {
            bytes.push(slot);
            bytes.extend(object.to_le_bytes());
            bytes.push(other);
        }
    }

    fn string(bytes: &mut Vec<u8>, text: &str) {
        let units: Vec<u16> = text.encode_utf16().collect();
        bytes.extend((units.len() as u32).to_le_bytes());
        for unit in units {
            bytes.extend(unit.to_le_bytes());
        }
    }

    /// Version 13: one road intersection (index 1), one road (2) linked to
    /// it, one bridge (3) on that road and one texture set.
    fn sample() -> Vec<u8> {
        let mut bytes = Vec::new();
        for count in [13_u16, 0, 1, 0, 1, 0, 1] {
            bytes.extend(count.to_le_bytes());
        }
        for value in [10.0_f32, 20.0, 0.5] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(3_u16.to_le_bytes());
        bytes.extend([1, 0]);
        links(&mut bytes, &[(0, 2, 0)]);
        for value in [10.0_f32, 20.0, 20.0, 20.0, 30.0, 20.0, 40.0, 20.0] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(4_u16.to_le_bytes());
        bytes.extend([0, 1, 1]);
        links(&mut bytes, &[(0, 1, 0)]);
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(0xABCD_u64.to_le_bytes());
        bytes.push(1);
        bytes.extend(1_u16.to_le_bytes());
        string(&mut bytes, "Asphalt");
        for _ in 0..7 {
            for word in [1_u32, 2, 3, 4, 5, 6, 7, 8] {
                bytes.extend(word.to_le_bytes());
            }
            for value in [1.0_f32, 2.0] {
                bytes.extend(value.to_le_bytes());
            }
            string(&mut bytes, "a");
            string(&mut bytes, "");
        }
        bytes
    }

    #[test]
    fn reads_every_object_of_a_current_network() {
        let roads = parse(&sample()).unwrap();
        assert_eq!(roads.version, 13);
        assert_eq!(roads.object_count(), 3);
        let intersection = &roads.road_intersections[0];
        assert_eq!(intersection.position, [10., 20.]);
        assert_eq!(intersection.texture_set, 3);
        assert!(intersection.flag && !intersection.flag_b);
        assert_eq!(
            intersection.links,
            [Link {
                slot: 0,
                object: 2,
                other_slot: 0
            }]
        );
        let road = &roads.roads[0];
        assert_eq!(road.points[3], [40., 20.]);
        assert!(!road.flag && road.flag_c && road.flag_b);
        assert_eq!(roads.spline(2), Some(road));
        assert_eq!(roads.spline(1), None);
        assert_eq!(roads.spline(0), None);
        assert_eq!(
            roads.bridges,
            [Bridge {
                spline: 2,
                embedded: None,
                object: 0xABCD,
                flag: true
            }]
        );
        let set = &roads.texture_sets[0];
        assert_eq!(set.name, "Asphalt");
        assert_eq!(set.layers.len(), 7);
        assert_eq!(set.layers[0].textures[0], (1, 2, 4 << 32 | 3));
        assert_eq!(set.layers[0].names, ["a".to_owned(), String::new()]);
    }

    #[test]
    fn current_networks_must_end_with_their_texture_sets() {
        let bytes = sample();
        assert_eq!(
            parse(&bytes[..bytes.len() - 1]),
            Err(WorldRoadsError::Truncated)
        );
        let mut longer = bytes;
        longer.push(0);
        assert_eq!(parse(&longer), Err(WorldRoadsError::TrailingBytes(1)));
    }

    #[test]
    fn older_networks_stop_after_the_bridges() {
        // Version 7: no bridge count, padding after the set and the flag.
        let mut bytes = Vec::new();
        for count in [7_u16, 0, 1, 0, 0, 0] {
            bytes.extend(count.to_le_bytes());
        }
        for value in [1.0_f32, 2.0, 0.0] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(5_u16.to_le_bytes());
        bytes.extend([0; 6]);
        bytes.extend([0, 1]);
        links(&mut bytes, &[]);
        bytes.extend([0xEE; 252]);
        let roads = parse(&bytes).unwrap();
        assert_eq!(roads.road_intersections.len(), 1);
        assert_eq!(roads.road_intersections[0].texture_set, 5);
        assert!(roads.road_intersections[0].flag_b);
        assert!(roads.texture_sets.is_empty());
    }

    #[test]
    fn id_groups_hold_flags_and_ids() {
        let mut bytes = 2_u32.to_le_bytes().to_vec();
        for word in [1_u32, 2] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(0_u64.to_le_bytes());
        bytes.extend(1_u64.to_le_bytes());
        bytes.extend([0; 8]);
        assert_eq!(
            parse_id_groups(&bytes),
            Ok(vec![(1, vec![0, 1]), (0, Vec::new())])
        );
        assert_eq!(
            parse_id_groups(&bytes[..bytes.len() - 1]),
            Err(WorldRoadsError::Truncated)
        );
    }

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
            let _ = parse(&bytes);
            let _ = parse_id_groups(&bytes);
        }

        #[test]
        fn mutated_samples_never_panic(index in 0_usize..700, value in any::<u8>()) {
            let mut bytes = sample();
            if let Some(byte) = bytes.get_mut(index) {
                *byte = value;
            }
            let _ = parse(&bytes);
        }
    }
}
