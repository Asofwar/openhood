//! The indexed geometry register read by the native lot routing manager.

use std::sync::Arc;

use super::Error;

/// Shapes and proxy records in the saved geometry register. Copies share the
/// shapes, so that a register with a few more costs little.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    records: Vec<GeometryRecord>,
    shapes: Vec<Arc<ObjectShape>>,
    proxies: Vec<Arc<[u32]>>,
}

/// An entry at a saved register index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeometryRecord {
    /// Native serialized discriminator.
    pub kind: u32,
    /// Referenced geometry index for type 1.
    pub proxy_target: Option<u32>,
    /// Native virtual owner (+0x7C), or None when a proxy has no resolvable target.
    pub owner: Option<u64>,
    /// Type-specific routing fields.
    pub data: GeometryData,
}

/// Query data for a direct shape or a reference with its own path mask.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GeometryData {
    /// A direct shape. Use [`Geometry::shape`] for the flags and contours.
    Shape {
        /// Position among direct shapes in serialization order.
        slot: u32,
        /// Base traversal cost.
        cost: f32,
        /// At least one non-null reference supplies a separate contour distance.
        has_proxies: bool,
        /// Owner that activates type 11, zero on other types.
        subject: u64,
        /// Type 7's explicit rectangle, in min X, min Z, max X, max Z order.
        bounds: Option<[f32; 4]>,
    },
    /// Type 1 expands the target and applies a separate permissions mask.
    Proxy {
        /// Extra contour distance.
        padding: f32,
        /// Allowed path families and modifiers.
        permissions: u64,
        /// Whether to use the target's classification and cost.
        inherit: bool,
    },
}

/// What a new reference to an object shape holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reference {
    /// Extra contour distance.
    pub padding: f32,
    /// Allowed path families and modifiers.
    pub permissions: u64,
    /// Whether to use the target's classification and cost.
    pub inherit: bool,
}

impl Reference {
    /// A reference for every path, with a class of its own.
    pub fn open(padding: f32) -> Self {
        Self {
            padding,
            permissions: u64::MAX,
            inherit: false,
        }
    }
}

impl Geometry {
    /// Looks up a saved 1-based ID regardless of file order.
    pub fn record(&self, index: u32) -> Option<&GeometryRecord> {
        self.records.get(index.checked_sub(1)? as usize)
    }

    /// Owner key used by the spatial lookup for this saved record.
    pub fn owner(&self, index: u32) -> Option<u64> {
        self.record(index)?.owner
    }

    /// Direct shape for a register ID. Proxies have no contours of their own.
    pub fn shape(&self, index: u32) -> Option<&ObjectShape> {
        match self.record(index)?.data {
            GeometryData::Shape { slot, .. } => self.shapes.get(slot as usize).map(AsRef::as_ref),
            GeometryData::Proxy { .. } => None,
        }
    }

    /// Direct object shapes (serialized type 4) in file order.
    pub fn object_shapes(&self) -> impl Iterator<Item = &ObjectShape> {
        self.shapes.iter().map(AsRef::as_ref).filter(|shape| {
            self.record(shape.index)
                .is_some_and(|entry| entry.kind == 4)
        })
    }

    /// Attached proxy IDs of a direct shape in saved order, including null slots.
    pub fn proxies(&self, index: u32) -> Option<&[u32]> {
        match self.record(index)?.data {
            GeometryData::Shape { slot, .. } => self.proxies.get(slot as usize).map(AsRef::as_ref),
            GeometryData::Proxy { .. } => None,
        }
    }

    /// An object shape in a register of its own, where it is record 1 and the
    /// references to it follow, with the register IDs these records have here.
    ///
    /// `None` when the shape is missing, is not of type 4, or a listed
    /// reference does not lead straight to it.
    pub fn extract(&self, index: u32) -> Option<(Self, Vec<u32>)> {
        let mut shape = *self.record(index)?;
        let GeometryData::Shape { slot, .. } = &mut shape.data else {
            return None;
        };
        if shape.kind != 4 {
            return None;
        }
        *slot = 0;
        let mut ids = vec![index];
        let mut records = vec![shape];
        let mut links = Vec::new();
        for &id in self.proxies(index)? {
            if id == 0 {
                links.push(0);
                continue;
            }
            let at = match ids.iter().position(|&known| known == id) {
                Some(at) => at,
                None => {
                    let mut proxy = *self.record(id)?;
                    if proxy.proxy_target != Some(index) {
                        return None;
                    }
                    proxy.proxy_target = Some(1);
                    ids.push(id);
                    records.push(proxy);
                    ids.len() - 1
                }
            };
            links.push(at as u32 + 1);
        }
        let mut shape = self.shape(index)?.clone();
        shape.index = 1;
        let geometry = Self {
            records,
            shapes: vec![shape.into()],
            proxies: vec![links.into()],
        };
        Some((geometry, ids))
    }

    /// A register of one object shape, as [`Geometry::direct`] makes it.
    pub fn object(shape: ObjectShape, cost: f32, references: &[Reference]) -> Self {
        Self::direct(4, shape, cost, references)
    }

    /// A register of one shape, which becomes record 1, and references to it.
    pub fn direct(kind: u32, mut shape: ObjectShape, cost: f32, references: &[Reference]) -> Self {
        shape.index = 1;
        let owner = shape.owner;
        let mut records = vec![GeometryRecord {
            kind,
            proxy_target: None,
            owner: Some(owner),
            data: GeometryData::Shape {
                slot: 0,
                cost,
                has_proxies: !references.is_empty(),
                subject: 0,
                bounds: None,
            },
        }];
        records.extend(references.iter().map(|reference| GeometryRecord {
            kind: 1,
            proxy_target: Some(1),
            owner: Some(!owner),
            data: GeometryData::Proxy {
                padding: reference.padding,
                permissions: reference.permissions,
                inherit: reference.inherit,
            },
        }));
        let links = (2..).take(references.len()).collect();
        Self {
            records,
            shapes: vec![shape.into()],
            proxies: vec![links],
        }
    }

    /// A register of one contour that counts for `subject` alone (type 11),
    /// which becomes record 1. It has no references.
    pub fn private(mut shape: ObjectShape, cost: f32, subject: u64) -> Self {
        shape.index = 1;
        Self {
            records: vec![GeometryRecord {
                kind: 11,
                proxy_target: None,
                owner: Some(shape.owner),
                data: GeometryData::Shape {
                    slot: 0,
                    cost,
                    has_proxies: false,
                    subject,
                    bounds: None,
                },
            }],
            shapes: vec![shape.into()],
            proxies: vec![Arc::default()],
        }
    }

    /// The direct shape of a register ID, for a change that keeps the ID.
    /// Copies of the register keep the old one.
    pub fn shape_mut(&mut self, index: u32) -> Option<&mut ObjectShape> {
        match self.record(index)?.data {
            GeometryData::Shape { slot, .. } => {
                self.shapes.get_mut(slot as usize).map(Arc::make_mut)
            }
            GeometryData::Proxy { .. } => None,
        }
    }

    /// Gives a direct shape another traversal cost. `None` for other records.
    pub fn set_cost(&mut self, index: u32, to: f32) -> Option<()> {
        let record = self.records.get_mut(index.checked_sub(1)? as usize)?;
        let GeometryData::Shape { cost, .. } = &mut record.data else {
            return None;
        };
        *cost = to;
        Some(())
    }

    /// Adds the records of another register after the present ones, and
    /// returns how far that moved their IDs.
    pub fn append(&mut self, other: &Self) -> u32 {
        let by = self.records.len() as u32;
        let slots = self.shapes.len() as u32;
        self.records.extend(other.records.iter().map(|record| {
            let mut record = *record;
            record.proxy_target = record.proxy_target.map(|id| id + by);
            if let GeometryData::Shape { slot, .. } = &mut record.data {
                *slot += slots;
            }
            record
        }));
        self.shapes.extend(other.shapes.iter().map(|shape| {
            let mut shape = ObjectShape::clone(shape);
            shape.index += by;
            shape.into()
        }));
        self.proxies.extend(other.proxies.iter().map(|links| {
            let moved = |&id: &u32| if id == 0 { 0 } else { id + by };
            links.iter().map(moved).collect()
        }));
        by
    }
}

/// The shared header and polygon groups of a direct routing shape.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectShape {
    /// Saved 1-based geometry index used by the spatial registers.
    pub index: u32,
    /// ID returned by the native shape's lot accessor.
    pub lot: u64,
    /// ID returned by the native shape's owner accessor.
    pub owner: u64,
    /// Native clearance at offset 0x30, used when flag 0x02000000 is set.
    pub clearance: f32,
    /// Packed native word at shape offset 0x34.
    pub flags: u32,
    /// Signed offset added to the owning object's placement level for types 4 and 5.
    pub level_offset: i8,
    /// Native options byte of types 4 and 5, or the single trailer byte of type 9.
    pub options: u8,
    /// Polygon groups in their saved order, including empty groups.
    pub groups: Vec<ShapeGroup>,
}

impl ObjectShape {
    /// Base kind returned by virtual slot zero for a serialized type 4 shape.
    pub const BASE_TYPE: u32 = 3;

    /// Signed selector byte. Type 7 uses a fixed selector instead.
    pub fn selector(&self) -> i8 {
        self.flags.to_le_bytes()[1] as i8
    }
}

/// Polygons grouped together by the game's shape reader.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeGroup {
    /// Each polygon is an ordered sequence of lot-local [X, Z] coordinates.
    pub contours: Vec<Vec<[f32; 2]>>,
    /// Cached bounds in the order min X, min Z, max X, max Z.
    pub bounds: [f32; 4],
    /// Whether the loader can use these polygons without rebuilding the footprint.
    pub cached: bool,
}

impl ShapeGroup {
    /// A usable group with these polygons.
    pub fn new(contours: Vec<Vec<[f32; 2]>>) -> Self {
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for &[x, z] in contours.iter().flatten() {
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(z);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(z);
        }
        Self {
            contours,
            bounds,
            cached: true,
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let (head, tail) = self.0.split_at_checked(n).ok_or(Error::Geometry)?;
        self.0 = tail;
        Ok(head)
    }

    fn field<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        self.take(N)?.try_into().map_err(|_| Error::Geometry)
    }

    fn word(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.field()?))
    }

    fn float(&mut self) -> Result<f32, Error> {
        Ok(f32::from_le_bytes(self.field()?))
    }

    fn items(&mut self, stride: usize) -> Result<&'a [u8], Error> {
        let size = (self.word()? as usize)
            .checked_mul(stride)
            .ok_or(Error::Geometry)?;
        self.take(size)
    }

    fn links(&mut self, version: u32) -> Result<Arc<[u32]>, Error> {
        if version < 5 {
            return Ok(match self.word()? {
                0 => Arc::new([]),
                id => Arc::new([id]),
            });
        }
        Ok(self
            .items(4)?
            .chunks_exact(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("proxy index")))
            .collect())
    }

    fn bounds(&mut self) -> Result<[f32; 4], Error> {
        Ok([self.float()?, self.float()?, self.float()?, self.float()?])
    }

    fn groups(&mut self) -> Result<Vec<ShapeGroup>, Error> {
        let mut groups = Vec::new();
        for _ in 0..self.word()? {
            let mut contours = Vec::new();
            for _ in 0..self.word()? {
                let vertices = self.items(8)?;
                let mut contour = Vec::with_capacity(vertices.len() / 8);
                let mut points = Reader(vertices);
                while !points.0.is_empty() {
                    contour.push([points.float()?, points.float()?]);
                }
                contours.push(contour);
            }
            let bounds = self.bounds()?;
            let [cached] = self.field()?;
            groups.push(ShapeGroup {
                contours,
                bounds,
                cached: cached != 0,
            });
        }
        Ok(groups)
    }
}

pub(super) fn parse(bytes: &[u8]) -> Result<Geometry, Error> {
    let mut input = Reader(bytes);
    let version = input.word()?;
    let shortest_record = match version {
        3 | 4 => 12,
        10 | 11 => 25,
        _ => return Err(Error::Geometry),
    };
    let count = input.word()? as usize;
    if count > input.0.len() / shortest_record {
        return Err(Error::Geometry);
    }
    let mut records = vec![None; count];
    let mut shapes = Vec::new();
    let mut proxies = Vec::new();
    for _ in 0..count {
        let index = input.word()?;
        let kind = input.word()?;
        let slot = index
            .checked_sub(1)
            .and_then(|n| records.get_mut(n as usize))
            .ok_or(Error::Geometry)?;
        if slot.is_some() || !(1..=11).contains(&kind) {
            return Err(Error::Geometry);
        }
        let mut proxy_target = None;
        let mut direct_owner = None;
        let data = if kind == 1 {
            proxy_target = Some(input.word()?);
            if version < 5 {
                GeometryData::Proxy {
                    padding: 0.123,
                    permissions: u64::MAX,
                    inherit: false,
                }
            } else {
                GeometryData::Proxy {
                    padding: input.float()?,
                    permissions: u64::from_le_bytes(input.field()?),
                    inherit: input.field::<1>()?[0] != 0,
                }
            }
        } else {
            let lot = u64::from_le_bytes(input.field()?);
            let owner = u64::from_le_bytes(input.field()?);
            direct_owner = Some(owner);
            let cost = input.float()?;
            let attached = input.links(version)?;
            let has_proxies = attached.iter().any(|id| *id != 0);
            proxies.push(attached);
            let clearance = input.float()?;
            let mut flags = input.word()?;
            if version < 5 && has_proxies {
                // Older registers include the attached shape in the five-bit count.
                const COUNT: u32 = 31 << 26;
                let units = if matches!(kind, 4 | 5) {
                    ObjectShape::BASE_TYPE
                } else {
                    1
                };
                flags = (flags & !COUNT) | (flags.wrapping_sub(units << 26) & COUNT);
            }
            let (groups, bounds) = if kind == 7 {
                (Vec::new(), Some(input.bounds()?))
            } else {
                (input.groups()?, None)
            };
            let (level_offset, options, subject) = match kind {
                4 | 5 => {
                    let [offset] = input.field()?;
                    let options = match version {
                        3 => 0xc0,
                        4 => input.field::<1>().map(|_| 0xc0)?,
                        10 => input.field::<1>()?[0] | 0x40,
                        _ => input.field::<1>()?[0],
                    };
                    (offset as i8, options, 0)
                }
                9 => (0, input.field::<1>()?[0], 0),
                11 => (0, 0, u64::from_le_bytes(input.field()?)),
                _ => (0, 0, 0),
            };
            let slot = shapes.len() as u32;
            shapes.push(Arc::new(ObjectShape {
                index,
                lot,
                owner,
                clearance,
                flags,
                level_offset,
                options,
                groups,
            }));
            GeometryData::Shape {
                slot,
                cost,
                has_proxies,
                subject,
                bounds,
            }
        };
        *slot = Some(GeometryRecord {
            kind,
            proxy_target,
            owner: direct_owner,
            data,
        });
    }
    if !input.0.is_empty() {
        return Err(Error::Geometry);
    }
    let mut records = records
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or(Error::Geometry)?;
    resolve_proxy_owners(&mut records);
    Ok(Geometry {
        records,
        shapes,
        proxies,
    })
}

/// A proxy's virtual owner is the ones' complement of its target's owner.
/// Resolve chains once; null, dangling and cyclic targets have no known owner.
fn resolve_proxy_owners(records: &mut [GeometryRecord]) {
    let mut visited = vec![false; records.len()];
    let mut chain = Vec::new();
    for start in 0..records.len() {
        let mut i = start;
        let mut owner = loop {
            if records[i].proxy_target.is_none() || visited[i] {
                break records[i].owner;
            }
            visited[i] = true;
            chain.push(i);
            let Some(next) = records[i].proxy_target.and_then(|n| n.checked_sub(1)) else {
                break None;
            };
            i = next as usize;
            if i >= records.len() {
                break None;
            }
        };
        while let Some(i) = chain.pop() {
            owner = owner.map(|id| !id);
            records[i].owner = owner;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn mixed_register() -> Vec<u8> {
        let mut bytes = [10_u32, 4, 2, 1, 4, 0.25_f32.to_bits()]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        bytes.extend(0x0100_0000_0000_0004u64.to_le_bytes());
        bytes.push(1);
        for (index, kind) in [(4_u32, 11_u32), (3, 7), (1, 4)] {
            bytes.extend(index.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
            bytes.extend(73u64.to_le_bytes());
            bytes.extend(92u64.to_le_bytes());
            bytes.extend(6.5_f32.to_le_bytes());
            bytes.extend(1u32.to_le_bytes());
            bytes.extend(2u32.to_le_bytes());
            bytes.extend(0.125_f32.to_le_bytes());
            bytes.extend(0x0001_0903u32.to_le_bytes());
            if kind == 7 {
                bytes.extend(
                    [1.0_f32, 2.0, 3.0, 4.0]
                        .into_iter()
                        .flat_map(f32::to_le_bytes),
                );
                continue;
            }
            bytes.extend(1u32.to_le_bytes());
            bytes.extend([0; 21]);
            match kind {
                11 => bytes.extend(239u64.to_le_bytes()),
                4 => bytes.extend([255, 1]),
                _ => unreachable!(),
            }
        }
        bytes
    }

    /// Two object shapes with a reference each and one without.
    fn linked_register() -> Vec<u8> {
        let mut bytes = [4_u32, 5, 4, 1, 1, 5, 1, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        for (index, kind, link) in [(1_u32, 4_u32, 4_u32), (2, 9, 5), (3, 5, 0)] {
            bytes.extend(index.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
            bytes.extend(10_u64.to_le_bytes());
            bytes.extend((100 + u64::from(index)).to_le_bytes());
            bytes.extend(1.5_f32.to_le_bytes());
            bytes.extend(link.to_le_bytes());
            bytes.extend(0.25_f32.to_le_bytes());
            bytes.extend(0x8201_0903_u32.to_le_bytes());
            bytes.extend(0_u32.to_le_bytes());
            if kind == 9 {
                bytes.push(12);
            } else {
                bytes.extend([255, 7]);
            }
        }
        bytes
    }

    #[test]
    fn version_four_reads_single_proxy_links_and_migrates_shape_bits() {
        let mut bytes = linked_register();
        let register = parse(&bytes).unwrap();
        assert_eq!(register.proxies(1), Some(&[4][..]));
        assert_eq!(register.proxies(2), Some(&[5][..]));
        assert_eq!(register.proxies(3), Some(&[][..]));
        assert_eq!(register.owner(4), Some(!101));
        assert_eq!(register.owner(5), Some(!102));
        assert_eq!(
            register.record(4).unwrap().data,
            GeometryData::Proxy {
                padding: 0.123,
                permissions: u64::MAX,
                inherit: false,
            }
        );
        let door = register.shape(1).unwrap();
        assert_eq!((door.level_offset, door.options), (-1, 0xc0));
        assert_eq!(door.flags, 0xf601_0903);
        let plain = register.shape(2).unwrap();
        assert_eq!((plain.options, plain.flags), (12, 0xfe01_0903));
        assert_eq!(register.shape(3).unwrap().flags, 0x8201_0903);
        for end in 0..bytes.len() {
            assert!(parse(&bytes[..end]).is_err());
        }
        bytes.push(0);
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn version_three_has_no_options_byte() {
        let mut bytes = linked_register();
        let newer = parse(&bytes).unwrap();
        bytes[0] = 3;
        assert!(parse(&bytes).is_err());
        // The options byte ends the first and the third record.
        bytes.pop();
        bytes.remove(8 + 24 + 8 + 38 - 1);
        assert_eq!(parse(&bytes).unwrap(), newer);
        for end in 0..bytes.len() {
            assert!(parse(&bytes[..end]).is_err());
        }
    }

    #[test]
    fn version_four_allows_a_register_of_short_proxy_records() {
        let bytes = [4_u32, 2, 1, 1, 2, 2, 1, 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        let register = parse(&bytes).unwrap();
        assert_eq!(register.record(1).unwrap().proxy_target, Some(2));
        assert_eq!(register.owner(1), None);
    }

    #[test]
    fn only_older_object_records_gain_the_compatibility_option() {
        let mut bytes = mixed_register();
        for (version, options) in [(10, 0x41), (11, 1)] {
            bytes[0] = version;
            assert_eq!(parse(&bytes).unwrap().shape(1).unwrap().options, options);
        }
    }

    #[test]
    fn exposes_geometry_of_each_kind_without_changing_the_object_iterator() {
        let bytes = mixed_register();
        let register = parse(&bytes).unwrap();
        assert_eq!(
            register
                .object_shapes()
                .map(|s| s.index)
                .collect::<Vec<_>>(),
            [1]
        );
        assert_eq!(register.shape(1).unwrap().level_offset, -1);
        assert_eq!(register.proxies(1), Some(&[2][..]));
        assert_eq!(register.proxies(2), None);
        assert_eq!(register.proxies(3), Some(&[2][..]));
        assert_eq!(register.proxies(4), Some(&[2][..]));
        assert!(register.shape(2).is_none());
        assert_eq!(register.owner(2), Some(!92));
        assert_eq!(
            register.record(2).unwrap().data,
            GeometryData::Proxy {
                padding: 0.25,
                permissions: 0x0100_0000_0000_0004,
                inherit: true,
            }
        );
        assert_eq!(register.shape(3).unwrap().selector(), 9);
        assert_eq!(register.shape(4).unwrap().groups.len(), 1);
        assert!(matches!(
            register.record(3).unwrap().data,
            GeometryData::Shape {
                bounds: Some([1.0, 2.0, 3.0, 4.0]),
                ..
            }
        ));
        assert!(matches!(
            register.record(4).unwrap().data,
            GeometryData::Shape {
                cost: 6.5,
                subject: 239,
                has_proxies: true,
                ..
            }
        ));
        for end in 0..bytes.len() {
            assert!(parse(&bytes[..end]).is_err());
        }
    }

    proptest! {
        #[test]
        fn corrupted_geometry_does_not_panic(
            raw in prop::collection::vec(any::<u8>(), 0..512),
            changes in prop::collection::vec((any::<usize>(), any::<u8>()), 0..16)
        ) {
            let mut bytes = mixed_register();
            for (at, bits) in changes {
                let i = at % bytes.len();
                bytes[i] ^= bits;
            }
            for input in [&raw, &bytes] {
                if let Ok(register) = parse(input) {
                    for shape in register.object_shapes() {
                        prop_assert!(register.shape(shape.index).is_some());
                    }
                }
            }
        }
    }

    #[test]
    fn a_shape_moves_to_another_register_with_its_references() {
        let register = parse(&linked_register()).unwrap();
        let (alone, ids) = register.extract(1).unwrap();
        assert_eq!(ids, [1, 4]);
        assert_eq!(alone.proxies(1), Some(&[2][..]));
        let mut other = register.clone();
        let by = other.append(&alone);
        assert_eq!(by, 5);
        let shape = other.shape(6).unwrap();
        assert_eq!((shape.index, shape.owner), (6, register.owner(1).unwrap()));
        assert_eq!(shape.groups, register.shape(1).unwrap().groups);
        assert_eq!(other.proxies(6), Some(&[7][..]));
        assert_eq!(other.record(7).unwrap().proxy_target, Some(6));
        assert_eq!(
            other.record(7).unwrap().data,
            register.record(4).unwrap().data
        );
        assert_eq!(other.record(4), register.record(4));
        // Neither a reference nor a shape of another type can be moved.
        assert!(register.extract(4).is_none());
        assert!(register.extract(2).is_none());
        assert!(register.extract(9).is_none());
    }

    #[test]
    fn preserves_null_proxy_slots_and_saved_order() {
        let mut bytes = mixed_register();
        let offset = 8 + 25 + 28;
        bytes.splice(
            offset..offset + 8,
            [4_u32, 2, 0, 2, 0].into_iter().flat_map(u32::to_le_bytes),
        );
        let register = parse(&bytes).unwrap();
        assert_eq!(register.proxies(4), Some(&[2, 0, 2, 0][..]));
        assert_eq!(register.proxies(0), None);
    }

    #[test]
    fn preserves_index_order_independently_of_serialization_order() {
        // Two proxy entries with no shape polygons, emitted in reverse ID order.
        let mut bytes = [11u32, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        for (index, target) in [(2u32, 1u32), (1, 2)] {
            bytes.extend(index.to_le_bytes());
            bytes.extend(1u32.to_le_bytes());
            bytes.extend(target.to_le_bytes());
            bytes.extend([0; 13]);
        }
        let parsed = parse(&bytes).unwrap();
        assert_eq!(parsed.record(1).unwrap().proxy_target, Some(2));
        assert_eq!(parsed.record(2).unwrap().proxy_target, Some(1));
        assert!(parsed.record(0).is_none());
        assert_eq!(parsed.owner(1), None);
        for end in 0..bytes.len() {
            assert!(parse(&bytes[..end]).is_err());
        }
        bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn proxy_owner_complements_the_target_once_per_indirection() {
        let proxy = GeometryData::Proxy {
            padding: 0.0,
            permissions: u64::MAX,
            inherit: true,
        };
        let mut records = [
            GeometryRecord {
                kind: 1,
                proxy_target: Some(3),
                owner: None,
                data: proxy,
            },
            GeometryRecord {
                kind: 4,
                proxy_target: None,
                owner: Some(0x1234),
                data: GeometryData::Shape {
                    slot: 0,
                    cost: 1.0,
                    has_proxies: false,
                    subject: 0,
                    bounds: None,
                },
            },
            GeometryRecord {
                kind: 1,
                proxy_target: Some(2),
                owner: None,
                data: proxy,
            },
        ];
        resolve_proxy_owners(&mut records);
        assert_eq!(
            records.map(|record| record.owner),
            [Some(0x1234), Some(0x1234), Some(!0x1234)]
        );
    }
}
