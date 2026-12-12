//! World queries shared by the individual refinement passes.

use super::super::path::Ray;
use super::boundary::BoundaryWorld;
use super::densify::SampleWorld;
use super::shortcut::ShortcutWorld;
use super::smooth::SmoothWorld;
use super::{point, Lot, LotView, PlanParams, PlanPoint, PostprocessWorld, Unsupported, Xz};

#[cfg(any(test, native_stubs))]
mod selection;

/// Saved road and lot state alongside the planner's ordinary queries.
pub(crate) trait Terrain {
    fn nearby_lot(&self, p: Xz, margin: f32) -> Result<Option<&LotView>, Unsupported>;
    fn on_surface(&self, point: Xz, sidewalk: bool) -> Result<bool, Unsupported>;
    fn crossings_enabled(&self) -> Result<bool, Unsupported>;
    fn island_routes(&self) -> bool;
    fn trace(&self, stage: &'static str);
}

#[cfg(native_stubs)]
impl Terrain for crate::route_search::world::SavedSearchWorld<'_> {
    fn nearby_lot(&self, p: Xz, margin: f32) -> Result<Option<&LotView>, Unsupported> {
        selection::lookup(self, p, margin)
    }

    fn on_surface(&self, p: Xz, sidewalk: bool) -> Result<bool, Unsupported> {
        let routing = self.routing.ok_or(Unsupported)?;
        Ok(routing.roads.as_ref().is_some_and(|roads| {
            if sidewalk {
                roads.on_sidewalk(p, true)
            } else {
                roads.on_road(p)
            }
        }))
    }

    fn crossings_enabled(&self) -> Result<bool, Unsupported> {
        super::super::streets::mark_crossings()
    }

    fn island_routes(&self) -> bool {
        crate::resources::installed_product_flags() & 0x4_0000 != 0
    }

    fn trace(&self, stage: &'static str) {
        self.trace_stage(stage);
    }
}

#[cfg(native_stubs)]
impl super::surface::SurfaceWorld for crate::route_search::world::SavedSearchWorld<'_> {
    fn basement(&self, p: PlanPoint) -> Result<bool, Unsupported> {
        let Some(lot) = self.lot_containing(p.x, p.z)? else {
            return Ok(false);
        };
        let local = lot.local([p.x, 0.0, p.z]);
        Ok(lot.basement_tile(local, p.level)? && !lot.in_pool(local, p.level)?)
    }

    fn special_lot(&self, p: PlanPoint) -> Result<bool, Unsupported> {
        Ok(self
            .lot_containing(p.x, p.z)?
            .is_some_and(|lot| lot.special))
    }
}

/// A pass uses a fixed obstacle filter and ray mask.
pub(super) struct Checks<'a, W> {
    pub(super) world: &'a W,
    pub(super) params: &'a PlanParams,
    pub(super) ray: Ray,
}

impl<W: PostprocessWorld> BoundaryWorld for Checks<'_, W> {
    fn near(&self, p: Xz, margin: f32) -> Result<Option<&LotView>, Unsupported> {
        self.world.nearby_lot(p, margin)
    }
    fn sidewalk(&self, p: Xz) -> Result<bool, Unsupported> {
        self.world.on_surface(p, true)
    }
    fn probe(&self, from: Xz, to: Xz) -> Result<bool, Unsupported> {
        self.road_ray(from, to)
    }
    fn clear_edge(&self, lot: Option<u64>, from: Xz, to: Xz) -> Result<bool, Unsupported> {
        let (a, b) = (point(from, 0), point(to, 0));
        match lot {
            Some(id) => self.ray.clear_lot(self.world, id, a, b, self.params),
            None => self.passable(a, b),
        }
    }
}

impl<W: PostprocessWorld> ShortcutWorld for Checks<'_, W> {
    fn lot(&self, p: Xz) -> Result<Option<Lot>, Unsupported> {
        self.world.lot(point(p, 0))
    }
    fn road(&self, p: Xz) -> Result<bool, Unsupported> {
        self.world.on_surface(p, false)
    }
    fn passable(&self, from: PlanPoint, to: PlanPoint) -> Result<bool, Unsupported> {
        self.ray.clear(self.world, from, to, self.params)
    }
    fn road_ray(&self, from: Xz, to: Xz) -> Result<bool, Unsupported> {
        self.world
            .world_ray(self.ray.mask, from, to, 0.25, 1.0, self.params)
    }
}

impl<W: PostprocessWorld> SmoothWorld for Checks<'_, W> {
    fn blocked(
        &self,
        lot: u64,
        from: PlanPoint,
        to: PlanPoint,
        radius: f32,
    ) -> Result<bool, Unsupported> {
        self.world
            .corridor_blocked(lot, from, to, radius, self.params)
    }
}

impl<W: PostprocessWorld> SampleWorld for Checks<'_, W> {
    fn submerged(&self, p: PlanPoint) -> Result<bool, Unsupported> {
        Ok(self.world.water_floor(p, true, false)? < self.world.sea_level())
    }
    fn special(&self, p: Xz) -> Result<bool, Unsupported> {
        self.world.special_lot(point(p, 0))
    }
    fn transition(&self, from: Xz, to: Xz) -> Result<Option<i16>, Unsupported> {
        if !self.world.island_routes() {
            return Ok(None);
        }
        let Some(hit) = self.world.crossing(from, to)?.filter(|hit| hit.lot.special) else {
            return Ok(None);
        };
        Ok(if hit.entry.is_some() {
            Some(1)
        } else if hit.exit.is_some() {
            Some(0)
        } else {
            None
        })
    }
}
