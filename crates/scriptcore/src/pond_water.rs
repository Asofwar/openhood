//! World water at a point: the sea and the world's ponds.
//!
//! A point holds pond water when a pond's quadtree marks it and the pond's
//! water level lies above the ground at level 0 there (a lot's floor on a
//! lot, the world terrain elsewhere). Ponds are tried in index order and the
//! first match wins. Some queries leave out water under a road bridge. Lot
//! ponds are separate and never answer these queries.

#![cfg_attr(not(native_stubs), allow(dead_code))]

use oh_formats::world_pond::WorldPond;

/// Height the queries report where there is no water and outside the world.
pub(crate) const NO_WATER: f32 = -100.;

/// What the water queries ask of the world.
pub(crate) trait WaterWorld {
    /// The world's ponds by index.
    fn ponds(&self) -> &[WorldPond];
    /// Height of the sea surface, when the world has a sea.
    fn sea_level(&self) -> Option<f32>;
    /// Height of level 0 at a point: the floor of the lot that holds it, or
    /// the world terrain; `None` outside the world.
    fn ground(&self, point: [f32; 2]) -> Option<f32>;
    /// Whether a road bridge spans the point.
    fn under_bridge(&self, point: [f32; 2]) -> bool;
}

/// Index of the first pond whose water covers the point.
pub(crate) fn pond_at(
    world: &impl WaterWorld,
    point: [f32; 2],
    skip_bridges: bool,
) -> Option<usize> {
    let mut ground = None;
    let pond = world.ponds().iter().position(|pond| {
        pond.water_at(point)
            && pond.water_level
                > *ground.get_or_insert_with(|| world.ground(point).unwrap_or(NO_WATER))
    })?;
    (!(skip_bridges && world.under_bridge(point))).then_some(pond)
}

/// Water level of the pond covering the point, leaving out water under
/// bridges.
pub(crate) fn pond_level(world: &impl WaterWorld, point: [f32; 2]) -> Option<f32> {
    pond_at(world, point, true).map(|pond| world.ponds()[pond].water_level)
}

/// The sea uses terrain height, including fountain surfaces. A world pond
/// uses the underlying floor and leaves out water below road bridges.
pub(crate) fn terrain_water(world: &impl WaterWorld, point: [f32; 2], height: f32) -> Option<i32> {
    const SEA: i32 = 2;
    const WORLD_POND: i32 = 8;
    if world.sea_level().is_some_and(|sea| sea > height) {
        return Some(SEA);
    }
    pond_at(world, point, true).map(|_| WORLD_POND)
}

/// Whether the point is under the sea or in a pond, bridges included.
pub(crate) fn wet(world: &impl WaterWorld, point: [f32; 2]) -> bool {
    let sea = world.sea_level().unwrap_or(NO_WATER);
    world.ground(point).is_some_and(|ground| ground <= sea)
        || pond_at(world, point, false).is_some()
}

/// Corners and level of a world pond as the pond info reports them: the
/// frame's corners from its far corner round, each far edge pulled one metre
/// in.
pub(crate) fn pond_corners(pond: &WorldPond) -> [[f32; 2]; 4] {
    let [min_x, min_z, max_x, max_z] = pond.tiles.map(|value| value as f32);
    [
        [max_x - 1., max_z - 1.],
        [max_x - 1., min_z],
        [min_x, min_z],
        [min_x, max_z - 1.],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::world_pond::WaterNode;

    fn pond(frame: [i32; 4], level: f32) -> WorldPond {
        WorldPond {
            version: 5,
            water_level: level,
            tiles: frame,
            centre: [0.; 2],
            geometry_version: 3,
            surface: Vec::new(),
            nodes: vec![
                WaterNode {
                    rect: frame.map(|value| value as f32),
                    leaf: false,
                    water: false,
                    flags: 0,
                    depth: 0,
                    children: [1, -1, -1, -1],
                },
                WaterNode {
                    rect: frame.map(|value| value as f32),
                    leaf: true,
                    water: true,
                    flags: 0,
                    depth: 1,
                    children: [-1; 4],
                },
            ],
            roots: vec![vec![0]],
        }
    }

    struct Lake {
        ponds: Vec<WorldPond>,
        bridge: bool,
    }

    impl WaterWorld for Lake {
        fn ponds(&self) -> &[WorldPond] {
            &self.ponds
        }
        fn sea_level(&self) -> Option<f32> {
            Some(5.)
        }
        fn ground(&self, [x, _]: [f32; 2]) -> Option<f32> {
            (x >= 0.).then_some(if x < 50. { 10. } else { 3. })
        }
        fn under_bridge(&self, _: [f32; 2]) -> bool {
            self.bridge
        }
    }

    #[test]
    fn terrain_checks_the_sea_strictly_before_ponds_and_excludes_bridges() {
        let mut lake = Lake {
            ponds: vec![pond([0, 0, 20, 20], 12.)],
            bridge: false,
        };
        let point = [5., 5.];
        assert_eq!(terrain_water(&lake, point, 4.9), Some(2));
        assert_eq!(terrain_water(&lake, point, 5.), Some(8));
        assert_eq!(terrain_water(&lake, [21., 5.], 10.), None);
        lake.bridge = true;
        assert_eq!(terrain_water(&lake, point, 4.9), Some(2));
        assert_eq!(terrain_water(&lake, point, 10.), None);
        lake.bridge = false;
        lake.ponds[0].water_level = 10.;
        assert_eq!(terrain_water(&lake, point, 10.), None);
    }

    #[test]
    fn the_first_pond_above_the_ground_wins() {
        let lake = Lake {
            ponds: vec![pond([0, 0, 20, 20], 9.), pond([0, 0, 20, 20], 12.)],
            bridge: false,
        };
        assert_eq!(pond_at(&lake, [5., 5.], true), Some(1));
        assert_eq!(pond_level(&lake, [5., 5.]), Some(12.));
        assert_eq!(pond_at(&lake, [25., 5.], true), None);
        assert_eq!(pond_level(&lake, [25., 5.]), None);
    }

    #[test]
    fn bridges_hide_pond_water_only_when_asked() {
        let lake = Lake {
            ponds: vec![pond([0, 0, 20, 20], 12.)],
            bridge: true,
        };
        assert_eq!(pond_at(&lake, [5., 5.], true), None);
        assert_eq!(pond_at(&lake, [5., 5.], false), Some(0));
        assert!(wet(&lake, [5., 5.]));
    }

    #[test]
    fn sea_covers_low_ground_and_the_world_edge_is_dry() {
        let lake = Lake {
            ponds: Vec::new(),
            bridge: false,
        };
        assert!(wet(&lake, [60., 5.]));
        assert!(!wet(&lake, [10., 5.]));
        assert!(!wet(&lake, [-1., 5.]));
    }

    #[test]
    fn pond_info_corners_pull_the_far_edges_in() {
        assert_eq!(
            pond_corners(&pond([10, 20, 40, 60], 1.)),
            [[39., 59.], [39., 20.], [10., 20.], [10., 59.]]
        );
    }
}
