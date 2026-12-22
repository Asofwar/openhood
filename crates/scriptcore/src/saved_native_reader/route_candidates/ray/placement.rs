//! A placement range includes body radii and does not require sight visibility.

use super::{distance2, manager_of_object, Point, Reader, RouteScene, Unsupported, PLACEMENT};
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
        let mut scene = reader.scene_for(PLACEMENT);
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
        // The box of a model without geometry. The original turns a negative
        // radius away before it looks at any body.
        if radius < 0. {
            return Ok(false);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::{sight::bridge_tests, READERS};

    #[test]
    fn an_empty_model_box_meets_nothing_however_near_an_unknown_body_is() {
        bridge_tests::mounted(vec![], &[], |_| {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let mut bodies = PlacementBodies::new(reader, 0, &[]);
            let at = [35., 2., 30.];
            bodies.scene.unknown.push((77, 0, 0, at, 1.));
            let upright = [0., 0., 0., 1.];
            let empty = [[f32::MAX; 3], [f32::MIN; 3]];
            assert_eq!(bodies.occupied(at, empty, upright), Ok(false));
            // A flat model still asks for the body.
            let flat = [[0.; 3]; 2];
            assert_eq!(bodies.occupied(at, flat, upright), Err(Unsupported));
        });
    }
}
