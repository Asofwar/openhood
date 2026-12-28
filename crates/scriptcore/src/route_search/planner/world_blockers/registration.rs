//! Transfer protruding lot geometry into the world's horizontal coordinate system.

use oh_formats::lot_routing::{Geometry, GeometryData, LotPlacement, ObjectShape};

use super::{contour, water_only, Blocker, Bounds, Point, ShapeOwner, Unsupported, WorldBlockers};

const LOT_EPSILON: f32 = 0.01;
const LOT_MARGIN: f32 = 0.25;
const BOAT_MARGIN: f32 = 0.75;

/// References that keep swimmers and boats away from a shape over the sea.
#[cfg(native_stubs)]
#[derive(Clone, Default)]
pub(crate) struct WaterLinks {
    /// The contour distance and the paths of each.
    pub(crate) references: Vec<(f32, u64)>,
    /// The shape has no areas of the second group, so that its box takes the
    /// distance of a reference as well.
    pub(crate) padded: bool,
}

/// What a shape and the references to it share in the world.
struct Direct<'a> {
    lot: u64,
    source: u64,
    selector: i8,
    subject: u64,
    owner_kind: ShapeOwner,
    bounds: Bounds,
    contours: &'a [Vec<Point>],
}

fn expand_bounds([x, z, right, bottom]: Bounds, by: f32) -> Bounds {
    [x - by, z - by, right + by, bottom + by]
}

/// How far a contour registered with `padding` may lie outside the shape's
/// own outline: with both margins, times the longest corner offset of
/// [`contour::expand`].
#[cfg(native_stubs)]
pub(crate) fn widest_contour(padding: f32) -> f32 {
    const CORNER: f32 = 6.4;
    (padding + LOT_MARGIN + BOAT_MARGIN) * CORNER
}

/// The largest padding of the shape and its references.
#[cfg(native_stubs)]
pub(crate) fn largest_padding(geometry: &Geometry, index: u32) -> Option<f32> {
    let shape = geometry.shape(index)?;
    let mut padding = shape.clearance.abs();
    for &id in geometry.proxies(index)? {
        if id == 0 {
            continue;
        }
        let GeometryData::Proxy { padding: by, .. } = geometry.record(id)?.data else {
            return None;
        };
        padding = padding.max(by.abs());
    }
    padding.is_finite().then_some(padding)
}

fn protrudes(bounds: Bounds, dimensions: [u32; 2]) -> bool {
    let [x, z, right, bottom] = bounds;
    x != right
        && z != bottom
        && (x < -LOT_EPSILON
            || z < -LOT_EPSILON
            || right > dimensions[0] as f32 + LOT_EPSILON
            || bottom > dimensions[1] as f32 + LOT_EPSILON)
}

fn bounds_of(contours: &[Vec<Point>]) -> Result<Bounds, Unsupported> {
    let mut points = contours.iter().flatten();
    let &[x, z] = points.next().ok_or(Unsupported)?;
    if !x.is_finite() || !z.is_finite() {
        return Err(Unsupported);
    }
    let mut bounds = [x, z, x, z];
    for &[x, z] in points {
        if !x.is_finite() || !z.is_finite() {
            return Err(Unsupported);
        }
        bounds[0] = x.min(bounds[0]);
        bounds[1] = z.min(bounds[1]);
        bounds[2] = x.max(bounds[2]);
        bounds[3] = z.max(bounds[3]);
    }
    Ok(bounds)
}

/// Routing references passing the unfiltered obstacle classification.
fn active_proxies(
    geometry: &Geometry,
    target: &ObjectShape,
) -> Result<Vec<(u64, f32)>, Unsupported> {
    let mut active = Vec::new();
    for &id in geometry.proxies(target.index).ok_or(Unsupported)? {
        if id == 0 {
            continue;
        }
        let record = geometry.record(id).ok_or(Unsupported)?;
        let GeometryData::Proxy {
            padding,
            permissions,
            inherit,
        } = record.data
        else {
            return Err(Unsupported);
        };
        if record.proxy_target != Some(target.index) || !padding.is_finite() {
            return Err(Unsupported);
        }
        if inherit || water_only(permissions) {
            active.push((permissions, padding));
        }
    }
    Ok(active)
}

impl WorldBlockers {
    /// A direct world shape is already in world coordinates. Only geometry
    /// crossing from a lot into the world gets the extra lot-edge margin.
    /// A `subject` other than 0 is the only follower that meets the shape.
    /// The references get the same margins as those of a lot shape.
    #[cfg(native_stubs)]
    pub(crate) fn add_exterior(
        &mut self,
        owner: u64,
        (sim, selector): (bool, i8),
        subject: u64,
        contours: Vec<Vec<Point>>,
        water: &WaterLinks,
    ) -> Result<(), Unsupported> {
        if owner == 0 {
            return Err(Unsupported);
        }
        if !contours.iter().all(Vec::is_empty) {
            let bounds = bounds_of(&contours)?;
            let owner_kind = if subject != 0 {
                // One follower meets it, so it is no object to the grid.
                ShapeOwner::Other
            } else if sim {
                ShapeOwner::Sim
            } else {
                ShapeOwner::Object
            };
            let direct = Direct {
                lot: 0,
                source: owner,
                selector,
                subject,
                owner_kind,
                bounds,
                contours: &contours,
            };
            for &(padding, mask) in &water.references {
                self.insert_reference(&direct, mask, padding, water.padded)?;
            }
            self.insert(Blocker {
                lot: 0,
                source: owner,
                key: owner,
                mask: u64::MAX,
                subject,
                selector,
                owner_kind,
                bounds,
                contours,
            });
        }
        self.exterior.insert(owner, (sim, selector));
        Ok(())
    }

    /// The caller has selected an object on the lot's base level, or its
    /// level-specific aggregate. References are visited through that shape.
    pub(crate) fn add_lot_shape(
        &mut self,
        placement: LotPlacement,
        dimensions: [u32; 2],
        geometry: &Geometry,
        index: u32,
        owner_kind: ShapeOwner,
        replacement: Option<&[Vec<Point>]>,
    ) -> Result<(), Unsupported> {
        let record = geometry.record(index).ok_or(Unsupported)?;
        let shape = geometry.shape(index).ok_or(Unsupported)?;
        if shape.flags & 0x7c00_0000 == 0 {
            return Ok(());
        }
        let class = match record.kind {
            4 => 8,
            9 | 10 => shape.flags as i8,
            11 => 0,
            _ => return Err(Unsupported),
        };
        if class <= 1 {
            return Ok(());
        }
        let GeometryData::Shape {
            has_proxies,
            subject,
            ..
        } = record.data
        else {
            return Err(Unsupported);
        };
        let (contours, local) = if let Some(rebuilt) = replacement {
            if rebuilt.iter().all(Vec::is_empty) {
                return Ok(());
            }
            (rebuilt, bounds_of(rebuilt)?)
        } else {
            let group = shape
                .groups
                .first()
                .filter(|group| group.cached)
                .ok_or(Unsupported)?;
            (group.contours.as_slice(), group.bounds)
        };
        if shape.lot != placement.id() || !local.into_iter().all(f32::is_finite) {
            return Err(Unsupported);
        }
        let clearance_enabled = shape.flags & 0x0200_0000 != 0;
        let clearance = if clearance_enabled && !has_proxies {
            shape.clearance
        } else {
            0.0
        };
        if !clearance.is_finite() {
            return Err(Unsupported);
        }
        let [x, z, right, bottom] = expand_bounds(local, clearance);
        if x == right || z == bottom {
            return Ok(());
        }
        let proxies = active_proxies(geometry, shape)?;
        let mut largest = clearance;
        if clearance_enabled {
            for &(_, padding) in &proxies {
                largest = largest.max(padding);
            }
        }
        if !protrudes(expand_bounds(local, largest), dimensions) {
            return Ok(());
        }

        let world: Vec<Vec<Point>> = contours
            .iter()
            .map(|outline| {
                outline
                    .iter()
                    .map(|&[x, z]| {
                        let [x, _, z] = placement.local_to_world([x, 0.0, z]);
                        [x, z]
                    })
                    .collect()
            })
            .collect();
        let bounds = bounds_of(&world)?;
        let owner_kind = if record.kind == 4 && shape.owner != 0 {
            owner_kind
        } else {
            ShapeOwner::Other
        };
        let direct = Direct {
            lot: placement.id(),
            source: shape.owner,
            selector: shape.selector(),
            subject,
            owner_kind,
            bounds,
            contours: &world,
        };
        let boxed = expand_bounds(expand_bounds(bounds, clearance), LOT_MARGIN);
        self.insert_expanded(&direct, (shape.owner, u64::MAX), boxed, LOT_MARGIN)?;
        for (mask, padding) in proxies {
            self.insert_reference(&direct, mask, padding, clearance_enabled)?;
        }
        Ok(())
    }

    /// Registers a reference to a shape. `padded` widens its box by the
    /// distance of the reference.
    fn insert_reference(
        &mut self,
        direct: &Direct<'_>,
        mask: u64,
        padding: f32,
        padded: bool,
    ) -> Result<(), Unsupported> {
        let margin = if mask != u64::MAX && (mask >> 32) & 0xe1c != 0 {
            BOAT_MARGIN
        } else {
            0.0
        };
        let distance = if mask == u64::MAX {
            0.0
        } else {
            padding + LOT_MARGIN + margin
        };
        let padding = if padded { padding } else { 0.0 };
        let bounds = expand_bounds(expand_bounds(direct.bounds, padding), margin);
        self.insert_expanded(direct, (!direct.source, mask), bounds, distance)
    }

    fn insert_expanded(
        &mut self,
        direct: &Direct<'_>,
        (key, mask): (u64, u64),
        bounds: Bounds,
        distance: f32,
    ) -> Result<(), Unsupported> {
        let mut contours = direct.contours.to_vec();
        for outline in &mut contours {
            contour::expand(outline, distance)?;
        }
        self.insert(Blocker {
            lot: direct.lot,
            source: direct.source,
            key,
            mask,
            subject: direct.subject,
            owner_kind: direct.owner_kind,
            selector: direct.selector,
            bounds,
            contours,
        });
        Ok(())
    }
}
