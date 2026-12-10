//! Placement and boundary portals from a version 5 lot-location resource.

use thiserror::Error;

const HEADER_SIZE: usize = 16;
const PLACEMENT_SIZE: usize = 223;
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
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PortalCost {
    /// GUID matched by RouteManager when updating an object's portals.
    pub owner: u64,
    /// Traversal cost restored from the portal record.
    pub cost: f32,
}

/// Placement of a lot in the world and its padded horizontal bounds.
#[derive(Clone, Copy, Debug)]
pub struct LotPlacement {
    id: u64,
    world_to_local: [f32; 16],
    local_to_world: [f32; 16],
    local_bounds: [f32; 4],
}

impl LotPlacement {
    /// Lot instance identifier stored in the location resource.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The stored, padded lot bounds in the order min X, min Z, max X, max Z.
    pub fn local_bounds(&self) -> [f32; 4] {
        self.local_bounds
    }

    /// Transforms an XYZ world position into the lot coordinate system.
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
}

impl LotRouting<'_> {
    /// Reads portal owners and costs, skipping each record's location variations.
    pub fn portal_costs(&self) -> Result<Vec<PortalCost>, Error> {
        let (header, mut remaining) = self
            .portal_section
            .split_at_checked(PORTAL_HEADER_SIZE)
            .ok_or(Error::PortalSection)?;
        let count = word(header, 4).ok_or(Error::PortalSection)?;
        if word(header, 0) != Some(10) || count > remaining.len() / BOUNDARY_PORTAL_SIZE {
            return Err(Error::PortalSection);
        }
        let mut portals = Vec::with_capacity(count);
        for _ in 0..count {
            let (record, tail) = remaining
                .split_at_checked(BOUNDARY_PORTAL_SIZE)
                .ok_or(Error::PortalSection)?;
            let variants_size = word(record, 98)
                .and_then(|count| count.checked_mul(56))
                .ok_or(Error::PortalSection)?;
            remaining = tail.get(variants_size..).ok_or(Error::PortalSection)?;
            portals.push(PortalCost {
                owner: u64::from_le_bytes(field(record, 4).ok_or(Error::PortalSection)?),
                cost: f32::from_le_bytes(field(record, 40).ok_or(Error::PortalSection)?),
            });
        }
        if !remaining.is_empty() {
            return Err(Error::PortalSection);
        }
        Ok(portals)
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
    if placement.len() < PLACEMENT_SIZE {
        return Err(Error::Placement);
    }

    let id = field(placement, 4)
        .map(u64::from_le_bytes)
        .ok_or(Error::Placement)?;
    let world_to_local = read_affine(placement, 43).ok_or(Error::Placement)?;
    let local_to_world = read_affine(placement, 107).ok_or(Error::Placement)?;
    let local_bounds: [f32; 4] = floats(placement, 207).ok_or(Error::Placement)?;
    if local_bounds[0] > local_bounds[2] || local_bounds[1] > local_bounds[3] {
        return Err(Error::Placement);
    }

    Ok(LotRouting {
        placement: LotPlacement {
            id,
            world_to_local,
            local_to_world,
            local_bounds,
        },
        portal_section,
    })
}

fn read_affine(bytes: &[u8], offset: usize) -> Option<[f32; 16]> {
    let matrix: [f32; 16] = floats(bytes, offset)?;
    (matrix[3] == 0.0 && matrix[7] == 0.0 && matrix[11] == 0.0 && matrix[15] == 1.0)
        .then_some(matrix)
}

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
