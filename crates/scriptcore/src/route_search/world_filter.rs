//! The goal filter queries ([`FilterWorld`]) over OpenHood's saved world.
//!
//! The lot tile tests reuse the level searches of the search world
//! (`0xADD7A0`, `0xADD800`) and the saved lot grids; the surface class
//! comes from [`super::world_candidate::WorldSources`]. The start test
//! `0xC73820`, the land grid of the routing host, the people query
//! `0x83B3A0`, the lot connectivity graph and the portal flood stay
//! [`Unsupported`], and so does the routing surface `0xC6A540`, which the
//! search world stream owns. The Russian specification is the "Мир проверки
//! кандидата и фильтра" section of `docs/scriptcore/RouteSearch.md`.

use crate::route_plan::Unsupported;

use super::{filter::FilterWorld, point::RoutePoint, world::SavedSearchWorld};

impl FilterWorld for SavedSearchWorld<'_> {
    /// `0xB01060(lot, 0xADD800(lot, point), 1)`.
    fn tile_level_above(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        let (local, level) = self.floor_cell(lot, point)?;
        self.view(lot)?.in_pool(local, level)
    }

    /// `0xB015B0(lot, 0xADD7A0(lot, point))`.
    fn tile_on_grid(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        let (_, level) = self.nearest_cell(lot, point)?;
        self.view(lot)?.basement_tile(level)
    }

    /// `0xB01060(lot, 0xADD7A0(lot, point), 1)`.
    fn tile_above(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        let (local, level) = self.nearest_cell(lot, point)?;
        self.view(lot)?.in_pool(local, level)
    }

    /// `0xB01550`: the cell of `0xADD800`; above level 0 false, else
    /// `0xAFD8B0` (lot water above the floor).
    fn pool_at(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        let (local, level) = self.floor_cell(lot, point)?;
        if level > 0 {
            return Ok(false);
        }
        self.grids(lot)?
            .water_above_floor([local.x, local.z], level)
    }

    /// The routing host reads its option `+0x30`, which no saved data
    /// carries; left unsupported.
    fn host_sub_path_footprints(&self) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }

    fn surface_kind(&self, x: f32, z: f32) -> Result<u32, Unsupported> {
        let surface = self.candidate.sources.surface.ok_or(Unsupported)?;
        surface(x, z).ok_or(Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use oh_world::native_objects::NativeObjects;

    use super::super::{
        world_candidate::{tests::point, WorldSources},
        world_lot::tests::lot_package,
    };
    use super::*;

    #[test]
    fn lot_tiles_answer_from_the_level_searches() {
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let ground = |_: f32, _: f32| Some(0.0);
        let surface = |x: f32, _: f32| (x > 0.0).then_some(4);
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &ground)
            .unwrap()
            .with_sources(
                &package,
                [0x77],
                WorldSources {
                    surface: Some(&surface),
                    ..WorldSources::default()
                },
            );
        // Tile (0, 0) lies in the exterior room on both levels.
        let ground_floor = point(0.5, 5.0, 0.5, 0);
        assert_eq!(world.tile_level_above(0x77, &ground_floor), Ok(false));
        assert_eq!(world.tile_on_grid(0x77, &ground_floor), Ok(false));
        assert_eq!(world.tile_above(0x77, &ground_floor), Ok(false));
        // No water surface on the lot: no pool.
        assert_eq!(world.pool_at(0x77, &ground_floor), Ok(false));
        // Level 1 (floor 3 above the origin) is never a pool.
        assert_eq!(world.pool_at(0x77, &point(0.5, 8.0, 0.5, 1)), Ok(false));
        assert_eq!(world.pool_at(0x78, &ground_floor), Err(Unsupported));
        assert_eq!(world.surface_kind(1.0, 0.0), Ok(4));
        assert_eq!(world.surface_kind(-1.0, 0.0), Err(Unsupported));
        assert_eq!(world.people_near(&ground_floor, 0.3, 0), Err(Unsupported));
        assert_eq!(world.ground_height(1.0, 1.0), Err(Unsupported));
    }
}
