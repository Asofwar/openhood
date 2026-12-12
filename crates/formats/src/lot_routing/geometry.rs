//! The indexed geometry register read by the native lot routing manager.

use super::Error;

/// Shapes and proxy records in the saved geometry register.
#[derive(Debug)]
pub struct Geometry {
    records: Vec<GeometryRecord>,
    shapes: Vec<ObjectShape>,
}

/// An entry at a saved register index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeometryRecord {
    /// Native serialized discriminator.
    pub kind: u32,
    /// Referenced geometry index for type 1.
    pub proxy_target: Option<u32>,
    /// Native virtual owner (+0x7C), or None when a proxy has no resolvable target.
    pub owner: Option<u64>,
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

    /// Direct object shapes (serialized type 4) in file order.
    pub fn object_shapes(&self) -> impl Iterator<Item = &ObjectShape> {
        self.shapes.iter()
    }
}

/// Type 4 object shape. Its native base type (virtual slot 0) is 3.
#[derive(Debug, PartialEq)]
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
    /// Signed offset added to the owning object's placement level.
    pub level_offset: i8,
    /// Native type 4 options byte at offset 0x41.
    pub options: u8,
    /// Polygon groups in their saved order, including empty groups.
    pub groups: Vec<ShapeGroup>,
}

impl ObjectShape {
    /// Base kind returned by virtual slot zero for a serialized type 4 shape.
    pub const BASE_TYPE: u32 = 3;

    /// Signed selector returned by the native type 4 virtual method at slot 0x0C.
    pub fn selector(&self) -> i8 {
        self.flags.to_le_bytes()[1] as i8
    }
}

/// Polygons grouped together by the game's shape reader.
#[derive(Debug, PartialEq)]
pub struct ShapeGroup {
    /// Each polygon is an ordered sequence of lot-local [X, Z] coordinates.
    pub contours: Vec<Vec<[f32; 2]>>,
    /// Cached bounds in the order min X, min Z, max X, max Z.
    pub bounds: [f32; 4],
    /// Whether the loader can use these polygons without rebuilding the footprint.
    pub cached: bool,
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

    fn groups(&mut self, keep: bool) -> Result<Vec<ShapeGroup>, Error> {
        let mut groups = Vec::new();
        for _ in 0..self.word()? {
            let mut contours = Vec::new();
            for _ in 0..self.word()? {
                let vertices = self.items(8)?;
                if keep {
                    let mut contour = Vec::with_capacity(vertices.len() / 8);
                    let mut points = Reader(vertices);
                    while !points.0.is_empty() {
                        contour.push([
                            f32::from_le_bytes(points.field()?),
                            f32::from_le_bytes(points.field()?),
                        ]);
                    }
                    contours.push(contour);
                }
            }
            let bounds = [self.float()?, self.float()?, self.float()?, self.float()?];
            let [cached] = self.field()?;
            if keep {
                groups.push(ShapeGroup {
                    contours,
                    bounds,
                    cached: cached != 0,
                });
            }
        }
        Ok(groups)
    }
}

pub(super) fn parse(bytes: &[u8]) -> Result<Geometry, Error> {
    let mut input = Reader(bytes);
    if !matches!(input.word()?, 10 | 11) {
        return Err(Error::Geometry);
    }
    let count = input.word()? as usize;
    if count > input.0.len() / 25 {
        // even the smallest entry occupies 25 bytes
        return Err(Error::Geometry);
    }
    let mut records = vec![None; count];
    let mut shapes = Vec::new();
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
        if kind == 1 {
            proxy_target = Some(input.word()?);
            input.take(13)?;
        } else {
            let lot = u64::from_le_bytes(input.field()?);
            let owner = u64::from_le_bytes(input.field()?);
            direct_owner = Some(owner);
            input.take(4)?;
            input.items(4)?; // references to other geometry entries
            let clearance = input.float()?;
            let flags = input.word()?;
            if kind == 7 {
                input.take(16)?;
            } else {
                let groups = input.groups(kind == 4)?;
                let tail = match kind {
                    4 | 5 => 2,
                    9 => 1,
                    11 => 8,
                    _ => 0,
                };
                let tail = input.take(tail)?;
                if kind == 4 {
                    shapes.push(ObjectShape {
                        index,
                        lot,
                        owner,
                        clearance,
                        flags,
                        level_offset: tail[0] as i8,
                        options: tail[1],
                        groups,
                    });
                }
            }
        }
        *slot = Some(GeometryRecord {
            kind,
            proxy_target,
            owner: direct_owner,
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
    Ok(Geometry { records, shapes })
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
        let mut records = [
            GeometryRecord {
                kind: 1,
                proxy_target: Some(3),
                owner: None,
            },
            GeometryRecord {
                kind: 4,
                proxy_target: None,
                owner: Some(0x1234),
            },
            GeometryRecord {
                kind: 1,
                proxy_target: Some(2),
                owner: None,
            },
        ];
        resolve_proxy_owners(&mut records);
        assert_eq!(
            records.map(|record| record.owner),
            [Some(0x1234), Some(0x1234), Some(!0x1234)]
        );
    }
}
