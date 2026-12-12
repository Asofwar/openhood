//! Water queries shared by route postprocessing.

use super::super::job::PlanPoint;
use super::{PlanNode, Unsupported};
use crate::route_search::world::SavedSearchWorld;

pub(super) const SHALLOW: u16 = 0x1000;
pub(super) const WADE: u16 = 0x80;
pub(super) const SWIM: u16 = 0x100;
pub(super) const DEPTH: u16 = SHALLOW | WADE | SWIM;
pub(super) const POND: u16 = 0x200;

/// Ground and surface probes use different switches for lots and ponds.
pub(crate) trait WaterWorld {
    fn water_floor(&self, point: PlanPoint, lots: bool, bridges: bool) -> Result<f32, Unsupported>;
    fn water_surface(
        &self,
        point: PlanPoint,
        bridges: bool,
        ponds: bool,
    ) -> Result<(f32, bool), Unsupported>;
    fn pond_level(&self, point: PlanPoint, bridges: bool) -> Result<Option<f32>, Unsupported>;
    fn swimming_lot(&self, point: PlanPoint, y: f32) -> Result<bool, Unsupported>;
    fn pond_on_lot(&self, point: PlanPoint) -> Result<Option<bool>, Unsupported>;
    /// Minimum distance by boat and ocean portal owner, if a manager exists.
    fn water_travel(&self) -> Result<Option<(f32, u64)>, Unsupported>;
}

impl WaterWorld for SavedSearchWorld<'_> {
    fn water_floor(&self, point: PlanPoint, lots: bool, bridges: bool) -> Result<f32, Unsupported> {
        self.ground_sample([point.x, point.z], point.level, lots, bridges, false)
    }

    fn water_surface(
        &self,
        point: PlanPoint,
        bridges: bool,
        ponds: bool,
    ) -> Result<(f32, bool), Unsupported> {
        let sample = self.surface_sample([point.x, point.z], point.level, bridges, ponds, true)?;
        Ok((sample.height, sample.pond))
    }

    fn pond_level(&self, point: PlanPoint, bridges: bool) -> Result<Option<f32>, Unsupported> {
        self.water_level_at(point.x, point.z, bridges)
    }

    fn swimming_lot(&self, point: PlanPoint, y: f32) -> Result<bool, Unsupported> {
        let Some(lot) = self.lot_containing(point.x, point.z)? else {
            return Ok(true);
        };
        if point.level != i32::from(lot.special) {
            return Ok(false);
        }
        let local = lot.local([point.x, y, point.z]);
        let level = lot.floor_level(local)?;
        Ok(!lot.in_pool(local, level)? && !lot.in_pool(local, level.wrapping_sub(1))?)
    }

    fn pond_on_lot(&self, point: PlanPoint) -> Result<Option<bool>, Unsupported> {
        let Some(lot) = self.lot_containing(point.x, point.z)? else {
            return Ok(None);
        };
        if point.level != 0 || lot.layer(0).is_none() {
            return Ok(Some(false));
        }
        let mut vertex = lot.local([point.x, 0.0, point.z]);
        let nearest = |v: f32| f32::from((v + 0.5).floor() as i32 as i8);
        vertex.x = nearest(vertex.x);
        vertex.z = nearest(vertex.z);
        let Some(surface) = lot.water_at(vertex)? else {
            return Ok(Some(false));
        };
        Ok(Some(surface > lot.floor(vertex, 0)?))
    }

    fn water_travel(&self) -> Result<Option<(f32, u64)>, Unsupported> {
        #[cfg(native_stubs)]
        if let Some(reader) = self.reader {
            let boat = crate::travel_settings::distances().boat.unwrap_or(40.0);
            return Ok(Some((boat, reader.ocean_portal_owner.unwrap_or_default())));
        }
        Ok(None)
    }
}

pub(super) fn xz(node: PlanNode) -> [f32; 2] {
    [node.position[0], node.position[2]]
}

pub(super) fn point([x, z]: [f32; 2], level: i16) -> PlanPoint {
    PlanPoint {
        x,
        z,
        level: i32::from(level),
    }
}

pub(super) fn place(mut node: PlanNode, [x, z]: [f32; 2], y: f32) -> PlanNode {
    node.position = [x, y, z];
    node
}

pub(super) fn along(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

pub(super) fn squared(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = a[0] - b[0];
    let dz = a[1] - b[1];
    dx * dx + dz * dz
}

/// Recompute both sides from the original endpoints to retain f32 rounding.
pub(super) fn boundary(
    a: [f32; 2],
    b: [f32; 2],
    mut on_left: impl FnMut([f32; 2]) -> Result<bool, Unsupported>,
) -> Result<[[f32; 2]; 2], Unsupported> {
    let mut lo = 0.0;
    let mut hi = 1.0;
    for _ in 0..10 {
        if squared(along(a, b, lo), along(a, b, hi)) < 0.0001 {
            break;
        }
        let mid = (lo + hi) * 0.5;
        if on_left(along(a, b, mid))? {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok([along(a, b, lo), along(a, b, hi)])
}

pub(super) fn water_kind(
    world: &impl WaterWorld,
    point: PlanPoint,
    depth: f32,
    sea: f32,
    ignore_pond: bool,
    height: Option<&mut f32>,
    bridges: bool,
) -> Result<u16, Unsupported> {
    let ground = world.water_floor(PlanPoint { level: 0, ..point }, true, bridges)?;
    if !world.swimming_lot(point, ground)? {
        return Ok(0);
    }
    let water = world
        .pond_level(point, bridges)?
        .filter(|_| !ignore_pond)
        .unwrap_or(sea);
    if let Some(out) = height {
        *out = ground;
    }
    let relative = ground - water;
    Ok(if relative < -depth {
        SWIM
    } else if relative >= -depth && relative < -0.5 {
        WADE
    } else if relative < 0.0 {
        SHALLOW
    } else {
        0
    })
}

pub(super) fn pond_kind(world: &impl WaterWorld, point: PlanPoint) -> Result<u16, Unsupported> {
    let wet = match world.pond_on_lot(point)? {
        Some(wet) => wet,
        None => match world.pond_level(point, true)? {
            Some(surface) => {
                world.water_floor(PlanPoint { level: 0, ..point }, false, true)? < surface
            }
            None => false,
        },
    };
    Ok(if wet { POND } else { 0 })
}

#[cfg(test)]
pub(super) mod cases;
