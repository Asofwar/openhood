//! Height of a route point in the saved world.

pub(crate) mod bridge;
mod cells;
pub(crate) mod foundation;
pub(crate) mod terrain;

use oh_dbpf::Package;
use std::collections::HashSet;

use super::{candidate::CandidateWorld, world::SavedSearchWorld};
use crate::route_plan::Unsupported;
pub(super) use cells::LotCells;

pub(super) const NO_HEIGHT: f32 = -100.;

/// A bridge footprint can exclude pond water even without deck slots.
pub(super) struct BridgeProfile {
    slots: Option<[[f32; 3]; 3]>,
}

/// Independent flags from the surface query. A pond can raise an existing
/// sea or lot surface without clearing their flags.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SurfaceSample {
    pub(crate) height: f32,
    pub(crate) lot: bool,
    pub(crate) bridge: bool,
    pub(crate) sea: bool,
    pub(crate) pond: bool,
    pub(crate) water: bool,
}

impl SurfaceSample {
    fn raise_to_sea(&mut self, sea: Option<f32>) {
        if let Some(sea) = sea.filter(|&sea| sea > self.height) {
            self.height = sea;
            self.sea = true;
            self.water = true;
            self.bridge = false;
        }
    }
}

pub(super) fn missing(height: f32) -> bool {
    (height - NO_HEIGHT).abs() <= 1. / 65536.
}

/// The grid retains depth-first manager order, including the global layer.
pub(super) fn ordered_lots(
    package: &Package,
    ids: impl IntoIterator<Item = u64>,
) -> Option<Vec<u64>> {
    let mut ids: HashSet<_> = ids.into_iter().collect();
    if ids.len() <= 1 {
        return Some(ids.into_iter().collect());
    }
    let mut order = crate::saved_world_objects::placement_order(package).ok()?;
    order.retain(|id| ids.remove(id));
    ids.is_empty().then_some(order)
}

/// The caller checks the old offsets before taking the next step. The
/// first point outside the 7-by-7 square therefore gets one probe too.
fn terrain_spiral(
    x: f32,
    z: f32,
    mut terrain: impl FnMut(f32, f32) -> Result<f64, Unsupported>,
) -> Result<f32, Unsupported> {
    let step = f64::from(0.02_f32);
    let (mut i, mut j) = (0_i32, 0_i32);
    let (mut di, mut dj) = (1, 0);
    loop {
        let sample = terrain(
            (f64::from(x) + f64::from(i) * step) as f32,
            (f64::from(z) + f64::from(j) * step) as f32,
        )?;
        if (sample - f64::from(NO_HEIGHT)).abs() as f32 > 1. / 65536.
            || sample.is_nan()
            || i > 3
            || j > 3
        {
            return Ok(sample as f32);
        }
        i += di;
        j += dj;
        if (i == -j) || (i == j && i < 0) || (i > 0 && i == j + 1) {
            (di, dj) = (dj, -di);
        }
    }
}

impl SavedSearchWorld<'_> {
    /// Resolve the Y of an explicit planning start. The subsequent point
    /// search determines its own level at the corrected position.
    pub(crate) fn plan_from_point_start(&self, point: [f32; 3]) -> Result<[f32; 3], Unsupported> {
        self.trace_stage("start.height");
        let [x, _, z] = point;
        let (level, surface) = if let Some(lot) = self.lot_containing(x, z)? {
            let local = lot.local(point);
            let nearest = lot.nearest_level(local, true)?;
            let basement = nearest < 0 && lot.basement_tile(local, nearest)?;
            let level = if nearest < 0 && !basement && !lot.in_pool(local, nearest)? {
                0
            } else {
                nearest
            };
            // The diving-lot test uses the original level, before promotion.
            (level, !(basement || (lot.special && nearest == 0)))
        } else {
            (0, true)
        };
        Ok([x, self.route_height_at(x, z, level, true, surface)?, z])
    }

    /// Ground-only and surface variants of a route search height query.
    pub(crate) fn route_height_at(
        &self,
        x: f32,
        z: f32,
        level: i32,
        bridges: bool,
        surface: bool,
    ) -> Result<f32, Unsupported> {
        if surface {
            self.surface_height_at(x, z, level, bridges, true)
        } else {
            // The additional containment test is gated by the houseboat
            // exclusion flag. The radial search keeps houseboats.
            self.floor_height_at(x, z, level, false)
        }
    }

    /// World ground on the given level, with the caller's lot boundary test.
    pub(crate) fn floor_height_at(
        &self,
        x: f32,
        z: f32,
        level: i32,
        exact: bool,
    ) -> Result<f32, Unsupported> {
        self.ground_sample([x, z], level, true, false, exact)
    }

    /// Ground lookup with independently selectable lot and bridge tests.
    pub(crate) fn ground_sample(
        &self,
        [x, z]: [f32; 2],
        level: i32,
        lots: bool,
        bridges: bool,
        exact: bool,
    ) -> Result<f32, Unsupported> {
        if !self.inside_world(x, z, true)? {
            return Ok(NO_HEIGHT);
        }
        if lots {
            for lot in self.lots_near(x, z) {
                let point = lot.local([x, 0., z]);
                let floor = lot.routing_floor(point, level, exact)?;
                if !missing(floor) {
                    return Ok(floor);
                }
            }
        }
        if bridges {
            if let Some(deck) = self.bridge_height([x, z])? {
                if !missing(deck.height) {
                    return Ok(deck.height);
                }
            }
        }
        self.terrain_at(x, z).map(|h| h as f32)
    }

    /// Height used by the planner, goals and filters with their individual
    /// bridge and pond switches.
    pub(crate) fn surface_height_at(
        &self,
        x: f32,
        z: f32,
        level: i32,
        bridges: bool,
        ponds: bool,
    ) -> Result<f32, Unsupported> {
        Ok(self
            .surface_sample([x, z], level, bridges, ponds, true)?
            .height)
    }

    /// Query the routing surface and return all five output flags together.
    pub(crate) fn surface_sample(
        &self,
        [x, z]: [f32; 2],
        level: i32,
        bridges: bool,
        ponds: bool,
        exact: bool,
    ) -> Result<SurfaceSample, Unsupported> {
        let mut result = SurfaceSample {
            height: NO_HEIGHT,
            ..Default::default()
        };
        if !self.inside_world(x, z, true)? {
            result.raise_to_sea(self.sea_level);
            return Ok(result);
        }
        for lot in self.lots_near(x, z) {
            let point = lot.local([x, 0., z]);
            let floor = lot.floor_at(point, level, exact)?;
            if missing(floor) {
                continue;
            }
            result.lot = true;
            result.height = floor;
            let local = lot.local([x, floor, z]);
            if lot.contains(local) {
                let support = lot.floor_level(local)?;
                if lot.in_pool(local, support)? {
                    result.height += 2.75;
                    result.water = true;
                    break;
                }
                if lot.raised_water(local, support)? {
                    result.height += 0.75;
                    result.water = true;
                    break;
                }
            }
            if self.on_platform(lot.id, x, z, level)? {
                result.height += 0.1875;
            } else if level == 0 {
                let water = lot.water_height(local)?;
                if water > f64::from(floor) {
                    result.height = water as f32;
                    result.water = true;
                }
            }
            result.raise_to_sea(self.sea_level);
            break;
        }
        if !result.lot && bridges {
            if let Some(deck) = self.bridge_height([x, z])? {
                result = deck;
                result.raise_to_sea(self.sea_level);
            }
        }
        if missing(result.height) && self.inside_world(x, z, false)? {
            result.height = terrain_spiral(x, z, |px, pz| self.terrain_at(px, pz))?;
        }
        if !result.lot {
            result.raise_to_sea(self.sea_level);
        }
        if ponds {
            if let Some(water) = self.water_level_at(x, z, bridges)? {
                if water > result.height && water > NO_HEIGHT && !missing(water) {
                    result.height = water;
                    result.pond = true;
                    result.water = true;
                }
            }
        }
        Ok(result)
    }

    pub(super) fn bridge_deck_height(
        &self,
        profile: BridgeProfile,
        [x, z]: [f32; 2],
    ) -> Result<f32, Unsupported> {
        match profile
            .slots
            .and_then(|slots| bridge::deck_height(slots, [x, z]))
        {
            Some(deck) => Ok(deck),
            None => Ok(self.surface_sample([x, z], 0, false, false, false)?.height),
        }
    }

    fn bridge_height(&self, [x, z]: [f32; 2]) -> Result<Option<SurfaceSample>, Unsupported> {
        if !self.bridge_layer()? {
            return Ok(None);
        }
        let Some(profile) = self.bridge_profile_at(x, z)? else {
            return Ok(None);
        };
        let deck = self.bridge_deck_height(profile, [x, z])?;
        let terrain = self.terrain_at(x, z)?;
        let covered = terrain > f64::from(deck);
        Ok(Some(SurfaceSample {
            height: if covered { terrain as f32 } else { deck },
            bridge: !covered,
            ..Default::default()
        }))
    }

    /// The water a visual floats on: the highest of the terrain, the sea and a
    /// pond, whatever a lot has built there.
    pub(crate) fn open_water_height(&self, [x, z]: [f32; 2]) -> Result<f32, Unsupported> {
        if !self.inside_world(x, z, true)? {
            return Ok(NO_HEIGHT);
        }
        let mut result = SurfaceSample {
            height: self.terrain_at(x, z)? as f32,
            ..Default::default()
        };
        result.raise_to_sea(self.sea_level);
        let pond = self.water_level_at(x, z, false)?;
        Ok(pond.map_or(result.height, |level| level.max(result.height)))
    }

    /// First pond covering the point above its floor. A bridge can exclude
    /// the pond even if its deck lies below the ground.
    pub(crate) fn water_level_at(
        &self,
        x: f32,
        z: f32,
        bridges: bool,
    ) -> Result<Option<f32>, Unsupported> {
        Ok(self.pond_at(x, z, bridges)?.map(|(_, level)| level))
    }

    /// Retain the first matching pond's identity for shoreline queries.
    pub(crate) fn pond_at(
        &self,
        x: f32,
        z: f32,
        bridges: bool,
    ) -> Result<Option<(usize, f32)>, Unsupported> {
        let ponds = self.candidate.sources.ponds;
        #[cfg(native_stubs)]
        let ponds = ponds.or_else(|| self.routing.map(|world| world.ponds.as_slice()));
        let ponds = ponds.ok_or(Unsupported)?;
        let mut floor = None;
        for (index, pond) in ponds.iter().enumerate() {
            if pond.water_at([x, z]) {
                let ground = match floor {
                    Some(h) => h,
                    None => *floor.insert(self.floor_height_at(x, z, 0, false)?),
                };
                if pond.water_level > ground {
                    if bridges && self.bridge_layer()? && self.bridge_at(x, z)? {
                        return Ok(None);
                    }
                    return Ok(Some((index, pond.water_level)));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn bridge_profile_at(
        &self,
        x: f32,
        z: f32,
    ) -> Result<Option<BridgeProfile>, Unsupported> {
        if let Some(find) = self.candidate.sources.bridges {
            return Ok(find(x, z)?.map(|slots| BridgeProfile { slots: Some(slots) }));
        }
        #[cfg(native_stubs)]
        if let Some(world) = self.routing {
            let Some(roads) = &world.roads else {
                return Ok(None);
            };
            let point = [x, z];
            let bridge = roads.bridge_for_point(
                point,
                |object| self.bridge_slots(object),
                |object| self.bridge_footprint(object, point),
            )?;
            return Ok(bridge.map(|deck| BridgeProfile { slots: deck.slots }));
        }
        Err(Unsupported)
    }

    /// Read immutable routing slots once and place them at the current pose.
    #[cfg(native_stubs)]
    pub(crate) fn bridge_slots(&self, object: u64) -> Result<Option<[[f32; 3]; 3]>, Unsupported> {
        self.with_routing_rows(object, |rows| {
            bridge::placed_slots(self.objects, object, rows)
        })
    }

    /// Test the live bridge outline past a road spline endpoint.
    #[cfg(native_stubs)]
    pub(crate) fn bridge_footprint(
        &self,
        object: u64,
        point: [f32; 2],
    ) -> Result<bool, Unsupported> {
        if self.objects.handle_for_guid(object).is_none() {
            return Ok(false);
        }
        let reader = self.reader.ok_or(Unsupported)?;
        bridge::footprint_holds(self.objects, &reader.footprints, object, point)
    }

    fn terrain_at(&self, x: f32, z: f32) -> Result<f64, Unsupported> {
        #[cfg(native_stubs)]
        if let Some(world) = self.routing {
            return world.terrain.height(x, z);
        }
        (self.ground)(x, z).map(f64::from).ok_or(Unsupported)
    }

    /// Intersect a world ray with a selected terrain block for a shore test.
    pub(crate) fn terrain_hit(
        &self,
        block: [i32; 2],
        origin: [f32; 3],
        delta: [f32; 3],
    ) -> Result<Option<(f32, f32)>, Unsupported> {
        #[cfg(native_stubs)]
        if let Some(world) = self.routing {
            return world.terrain.hit(block, origin, delta);
        }
        #[cfg(not(native_stubs))]
        let _ = (block, origin, delta);
        Err(Unsupported)
    }

    pub(crate) fn inside_world(&self, x: f32, z: f32, expanded: bool) -> Result<bool, Unsupported> {
        let check = |[min_x, min_z, max_x, max_z]: [f32; 4], ocean_lots: bool| {
            let extra = if expanded && ocean_lots { 2048. } else { 0. };
            x >= min_x && z >= min_z && x < max_x && z < max_z + extra
        };
        if let Some(bounds) = self.candidate.sources.extents {
            return Ok(check(bounds, self.candidate.sources.ocean_lots));
        }
        #[cfg(native_stubs)]
        if let Some(world) = self.routing {
            return Ok(check(
                world.extents.ok_or(Unsupported)?,
                crate::resources::installed_product_flags() & 0x40000 != 0,
            ));
        }
        Ok(x.is_finite() && z.is_finite())
    }
}

#[cfg(test)]
mod tests;
