//! Placement and boundary portals from a version 5 lot-location resource.

use thiserror::Error;

mod geometry;
mod levels;
pub use geometry::{Geometry, GeometryData, GeometryRecord, ObjectShape, Reference, ShapeGroup};
pub use levels::{LevelGeometryRef, LevelMaskLeaf, LevelMaskNode, LevelMaskRef, RoutingLevel};

const HEADER_SIZE: usize = 16;
const PORTAL_HEADER_SIZE: usize = 8;
const BOUNDARY_PORTAL_SIZE: usize = 102;
const ROUTE_THROUGH: usize = 0xb828;

/// A saved ground-level connection between a lot and the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoundaryPortal {
    /// Lot-local identifier shared by the routing records of this portal.
    pub id: u64,
    /// Entrance on the lot, in lot-local X/Z.
    pub lot_xz: [f32; 2],
    /// Entrance on the world terrain, in world X/Z.
    pub world_xz: [f32; 2],
}

/// A routing portal and its traversal cost in a saved lot.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PortalCost {
    /// GUID matched by RouteManager when updating an object's portals.
    pub owner: u64,
    /// Traversal cost restored from the portal record.
    pub cost: f32,
    /// First saved endpoint in the portal's routing space.
    pub start: PortalEndpoint,
    /// Second saved endpoint in the portal's routing space.
    pub end: PortalEndpoint,
}

/// Lot-local horizontal coordinates and signed routing level.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PortalEndpoint {
    pub x: f32,
    pub z: f32,
    pub level: i32,
}

fn portal_endpoint(record: &[u8], offset: usize) -> Result<PortalEndpoint, Error> {
    Ok(PortalEndpoint {
        x: f32::from_le_bytes(field(record, offset).ok_or(Error::PortalSection)?),
        z: f32::from_le_bytes(field(record, offset + 4).ok_or(Error::PortalSection)?),
        level: i32::from_le_bytes(field(record, offset + 8).ok_or(Error::PortalSection)?),
    })
}

/// Placement of a lot in the world and its padded horizontal bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LotPlacement {
    id: u64,
    main_entrance: i32,
    base_level: i32,
    ground_material: u32,
    terrain_levels: u32,
    world_to_local: [f32; 16],
    local_to_world: [f32; 16],
    local_bounds: [f32; 4],
}

impl LotPlacement {
    /// Lot instance identifier stored in the location resource.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Index of the boundary portal that is the lot's main entrance, or -1.
    /// The portal's owner GUID is `index << 16 | 0x1205`.
    pub fn main_entrance(&self) -> i32 {
        self.main_entrance
    }

    /// Whether terrain material footprints have already been built for this floor.
    /// The mask is relative to the lowest saved level and is absent before version 10.
    pub fn terrain_footprints_ready(&self, level: i32) -> bool {
        self.terrain_levels & 1u32.wrapping_shl(level.wrapping_sub(self.base_level) as u32) != 0
    }

    /// Ground material outside the terrain contours. Zero defers to the world.
    pub fn ground_material(&self) -> u32 {
        self.ground_material
    }

    /// The stored, padded lot bounds in the order min X, min Z, max X, max Z.
    pub fn local_bounds(&self) -> [f32; 4] {
        self.local_bounds
    }

    /// Transforms an XYZ world position into the lot coordinate system.
    #[inline]
    pub fn world_to_local(&self, world: [f32; 3]) -> [f32; 3] {
        transform(&self.world_to_local, world)
    }

    /// Transforms an XYZ lot position into the world coordinate system.
    pub fn local_to_world(&self, local: [f32; 3]) -> [f32; 3] {
        transform(&self.local_to_world, local)
    }

    /// Whether a world XYZ point projects within the padded horizontal lot bounds.
    pub fn contains_world_xz(&self, world: [f32; 3]) -> bool {
        let [x, _, z] = self.world_to_local(world);
        let [min_x, min_z, max_x, max_z] = self.local_bounds;
        (min_x..=max_x).contains(&x) && (min_z..=max_z).contains(&z)
    }
}

/// Verified placement and section boundaries for a lot.
#[derive(Debug)]
pub struct LotRouting<'a> {
    placement: LotPlacement,
    portal_section: &'a [u8],
    level_section: &'a [u8],
    geometry_section: &'a [u8],
}

impl<'a> LotRouting<'a> {
    /// Decodes the saved spatial geometry register.
    pub fn geometry(&self) -> Result<Geometry, Error> {
        geometry::parse(self.geometry_section)
    }

    /// Decodes routing spaces using the geometry register decoded from this lot.
    pub fn levels(&self, geometry: &Geometry) -> Result<Vec<RoutingLevel<'_>>, Error> {
        levels::parse(self.level_section, |id| geometry.record(id).is_some())
    }

    /// The version of the portal section and its records, each with its location
    /// variations.
    pub fn portal_records(&self) -> Result<(u32, Vec<&'a [u8]>), Error> {
        let (header, mut remaining) = self
            .portal_section
            .split_at_checked(PORTAL_HEADER_SIZE)
            .ok_or(Error::PortalSection)?;
        let count = word(header, 4).ok_or(Error::PortalSection)?;
        let version = u32::from_le_bytes(field(header, 0).ok_or(Error::PortalSection)?);
        // The size of a record, and whether its last word counts variations.
        let (size, varies) = match version {
            5 => (90, false),
            6..=9 => (98, true),
            10 => (BOUNDARY_PORTAL_SIZE, true),
            _ => return Err(Error::PortalSection),
        };
        if count > remaining.len() / size {
            return Err(Error::PortalSection);
        }
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            let variants_size = if varies {
                word(remaining, size - 4)
                    .and_then(|count| count.checked_mul(56))
                    .ok_or(Error::PortalSection)?
            } else {
                0
            };
            let (record, tail) = size
                .checked_add(variants_size)
                .and_then(|size| remaining.split_at_checked(size))
                .ok_or(Error::PortalSection)?;
            remaining = tail;
            records.push(record);
        }
        if !remaining.is_empty() {
            return Err(Error::PortalSection);
        }
        Ok((version, records))
    }

    /// Reads portal owners and costs, skipping each record's location variations.
    pub fn portal_costs(&self) -> Result<Vec<PortalCost>, Error> {
        let (_, records) = self.portal_records()?;
        records
            .into_iter()
            .map(|record| {
                Ok(PortalCost {
                    owner: u64::from_le_bytes(field(record, 4).ok_or(Error::PortalSection)?),
                    cost: f32::from_le_bytes(field(record, 40).ok_or(Error::PortalSection)?),
                    start: portal_endpoint(record, 16)?,
                    end: portal_endpoint(record, 28)?,
                })
            })
            .collect()
    }

    /// Returns the lot's placement independently of the resource bytes.
    pub fn placement(&self) -> LotPlacement {
        self.placement
    }

    /// Reads a version 10 section of fixed-size boundary-only portal records.
    ///
    /// Sections containing other portal record layouts return an error.
    pub fn boundary_portals(&self) -> Result<Vec<BoundaryPortal>, Error> {
        let bytes = self.portal_section;
        let (header, records) = bytes
            .split_at_checked(PORTAL_HEADER_SIZE)
            .ok_or(Error::PortalSection)?;
        if word(header, 0) != Some(10)
            || word(header, 4).and_then(|count| count.checked_mul(BOUNDARY_PORTAL_SIZE))
                != Some(records.len())
        {
            return Err(Error::PortalSection);
        }

        records
            .chunks_exact(BOUNDARY_PORTAL_SIZE)
            .map(|record| {
                let id = field(record, 4)
                    .map(u64::from_le_bytes)
                    .filter(|id| id & 0xffff == 0x1205)
                    .ok_or(Error::PortalSection)?;
                if word(record, 48) != Some(ROUTE_THROUGH)
                    || word(record, 60) != Some(ROUTE_THROUGH)
                {
                    return Err(Error::PortalSection);
                }
                let lot_xz = floats(record, 16).ok_or(Error::PortalSection)?;
                let world_xz = floats(record, 86).ok_or(Error::PortalSection)?;
                Ok(BoundaryPortal {
                    id,
                    lot_xz,
                    world_xz,
                })
            })
            .collect()
    }
}

/// Failure to read the supported LOT_LOCATION layout.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("unsupported lot location header")]
    Header,
    #[error("invalid lot location section sizes")]
    SectionSizes,
    #[error("invalid lot placement fields")]
    Placement,
    #[error("unsupported or invalid lot boundary portal section")]
    PortalSection,
    #[error("invalid or unsupported spatial geometry register")]
    Geometry,
    #[error("invalid or unsupported routing level section")]
    LevelSection,
}

/// Reads lot placement and locates the navigation sections.
pub fn parse(bytes: &[u8]) -> Result<LotRouting<'_>, Error> {
    if word(bytes, 0) != Some(5) || word(bytes, 4) != Some(2) {
        return Err(Error::Header);
    }
    let placement_size = word(bytes, 12).ok_or(Error::Header)?;
    let portal_size = word(bytes, 16).ok_or(Error::SectionSizes)?;
    let (placement, rest) = bytes
        .get(HEADER_SIZE..)
        .and_then(|rest| rest.split_at_checked(placement_size))
        .ok_or(Error::SectionSizes)?;
    let (portal_section, rest) = rest
        .split_at_checked(portal_size)
        .ok_or(Error::SectionSizes)?;
    let level_size = word(rest, 0).ok_or(Error::SectionSizes)?;
    let geometry_size = word(rest, 4).ok_or(Error::SectionSizes)?;
    let trailing = 8usize
        .checked_add(level_size)
        .and_then(|offset| offset.checked_add(geometry_size))
        .and_then(|offset| rest.get(offset..))
        .ok_or(Error::SectionSizes)?;
    let trailer_size = word(trailing, 0)
        .and_then(|count| count.checked_mul(8))
        .and_then(|size| size.checked_add(4));
    if trailer_size != Some(trailing.len()) {
        return Err(Error::SectionSizes);
    }
    let bounds_offset = word(placement, 195)
        .and_then(|count| count.checked_mul(4))
        .and_then(|size| size.checked_add(207))
        .ok_or(Error::Placement)?;
    let id = field(placement, 4)
        .map(u64::from_le_bytes)
        .ok_or(Error::Placement)?;
    let main_entrance = field(placement, 24)
        .map(i32::from_le_bytes)
        .ok_or(Error::Placement)?;
    let base_level = field(placement, 36)
        .map(i32::from_le_bytes)
        .ok_or(Error::Placement)?;
    let world_to_local = read_affine(placement, 43).ok_or(Error::Placement)?;
    let local_to_world = read_affine(placement, 107).ok_or(Error::Placement)?;
    let local_bounds: [f32; 4] = floats(placement.get(bounds_offset..).ok_or(Error::Placement)?, 0)
        .ok_or(Error::Placement)?;
    if local_bounds[0] > local_bounds[2] || local_bounds[1] > local_bounds[3] {
        return Err(Error::Placement);
    }
    // The ground material follows the first optional placement word.
    // Version 10 appends the mask after it. Bounds-only records have neither.
    let (ground_material, terrain_levels) = match word(bytes, 8) {
        Some(10 | 11) if placement.len() - bounds_offset >= 16 + 12 => {
            let start = placement.len() - 8;
            (
                u32::from_le_bytes(field(placement, start).ok_or(Error::Placement)?),
                u32::from_le_bytes(field(placement, start + 4).ok_or(Error::Placement)?),
            )
        }
        Some(9) if placement.len() - bounds_offset >= 16 + 8 => (
            u32::from_le_bytes(*placement.last_chunk().ok_or(Error::Placement)?),
            0,
        ),
        _ => (0, 0),
    };

    // The geometry length includes its own version. The following trailer
    // starts with its version before the count validated above.
    let geometry_start = 4usize.checked_add(level_size).ok_or(Error::SectionSizes)?;
    let geometry_end = geometry_start
        .checked_add(geometry_size)
        .ok_or(Error::SectionSizes)?;
    Ok(LotRouting {
        placement: LotPlacement {
            id,
            main_entrance,
            base_level,
            ground_material,
            terrain_levels,
            world_to_local,
            local_to_world,
            local_bounds,
        },
        portal_section,
        level_section: rest.get(8..geometry_start).unwrap_or_default(),
        geometry_section: rest
            .get(geometry_start..geometry_end)
            .ok_or(Error::SectionSizes)?,
    })
}

fn read_affine(bytes: &[u8], offset: usize) -> Option<[f32; 16]> {
    let matrix: [f32; 16] = floats(bytes, offset)?;
    (matrix[3] == 0.0 && matrix[7] == 0.0 && matrix[11] == 0.0 && matrix[15] == 1.0)
        .then_some(matrix)
}

#[inline]
fn transform(matrix: &[f32; 16], [x, y, z]: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|column| {
        x * matrix[column] + y * matrix[4 + column] + z * matrix[8 + column] + matrix[12 + column]
    })
}

fn word(bytes: &[u8], offset: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(field(bytes, offset)?)).ok()
}

fn field<const N: usize>(bytes: &[u8], offset: usize) -> Option<[u8; N]> {
    bytes.get(offset..)?.first_chunk().copied()
}

fn floats<const N: usize>(bytes: &[u8], offset: usize) -> Option<[f32; N]> {
    let mut values = [0.0; N];
    for (index, value) in values.iter_mut().enumerate() {
        *value = f32::from_le_bytes(field(bytes, offset + index * 4)?);
        if !value.is_finite() {
            return None;
        }
    }
    Some(values)
}
