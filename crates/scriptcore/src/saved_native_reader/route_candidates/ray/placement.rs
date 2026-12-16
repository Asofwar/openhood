//! A placement range includes body radii and does not require sight visibility.

use super::{distance2, manager_of_object, Point, Reader, RouteScene, Unsupported, ENABLED};
use crate::saved_native_reader::{
    offscreen_road::slope::Bounds,
    query_index::{Reach, SpatialGrid},
};
use oh_world::native_objects::rotate_vector;

pub(in crate::saved_native_reader) struct PlacementBodies {
    scene: RouteScene,
    grid: SpatialGrid,
}

impl PlacementBodies {
    pub(in crate::saved_native_reader) fn new(
        reader: &Reader,
        subject: u64,
        ignored: &[u64],
    ) -> Self {
        let mut scene = reader.scene_for(ENABLED | 0x70);
        let include = |owner: u64, level| {
            owner != subject
                && level != i32::MIN
                && !ignored.contains(&owner)
                && manager_of_object(reader, owner) != Some(0)
        };
        scene.records.retain(|r| include(r.owner, r.level));
        scene
            .unknown
            .retain(|&(id, _, level, _, _)| include(id, level));
        let grid = SpatialGrid::new(scene.records.iter().map(|r| Reach::Sphere {
            centre: r.item.center,
            extra: r.item.bound_squared.sqrt(),
        }));
        Self { scene, grid }
    }

    pub(in crate::saved_native_reader) fn occupied(
        &self,
        point: Point,
        [low, high]: Bounds,
        rotation: [f32; 4],
    ) -> Result<bool, Unsupported> {
        let mut half = [0, 1, 2].map(|i| (high[i] - low[i]) * 0.5);
        half[1] = half[1].max(0.1);
        let offset = rotate_vector(rotation, [0, 1, 2].map(|i| (high[i] + low[i]) * 0.5));
        let center = [0, 1, 2].map(|i| point[i] + offset[i]);
        let radius = half[0].max(half[2]) * 2.;
        let hit = |i: usize| {
            let body = &self.scene.records[i].item;
            body.touches_range(true, point, radius) == Some(true)
                && body.overlaps_box(half, center, rotation)
        };
        let blocked = match self.grid.candidates(point, radius) {
            Some(ids) => ids.into_iter().any(|i| hit(i as usize)),
            None => (0..self.scene.records.len()).any(hit),
        };
        if !blocked
            && self
                .scene
                .unknown
                .iter()
                .any(|&(_, _, _, at, reach)| distance2(point, at) <= (reach + radius).powi(2))
        {
            return Err(Unsupported);
        }
        Ok(blocked)
    }
}
