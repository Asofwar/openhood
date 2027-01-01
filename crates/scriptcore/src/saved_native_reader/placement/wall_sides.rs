//! Edges of the tile grid where an object needs a wall, and where none may
//! stand. See docs/scriptcore/WorldPlacement.md.

use super::areas::side_edges;
use oh_formats::objd::DirectedWallCutout;

/// Two corners of the tile grid that are one tile, or one diagonal, apart.
pub(in crate::saved_native_reader) type Edge = [[i32; 2]; 2];

const NEEDED: u32 = 0x3f;
const FREE: u32 = 0xfc0;
const BACK: u32 = 2;
const ON_WALL: u32 = 0x4000;

/// An edge that needs a wall, and how far the object's side is from it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::saved_native_reader) struct Needed {
    pub edge: Edge,
    pub distance: f32,
}

/// The edges that one pose of an object asks about.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::saved_native_reader) struct WallSides {
    pub needed: Vec<Needed>,
    pub free: Vec<Edge>,
}

/// Splits the wall word of a catalog object into the sides that need a wall
/// and the sides that must be free. An object that only says that it goes on
/// a wall needs one behind it.
fn wanted(wall_placement: u32) -> (u32, u32) {
    let sides = (wall_placement & NEEDED, wall_placement & FREE);
    if sides == (0, 0) && wall_placement & ON_WALL != 0 {
        (BACK, 0)
    } else {
        sides
    }
}

/// The edges of an object without a cut. `bounds` encloses its areas on its
/// own level as low X, low Z, high X and high Z; `at` is on the lot, and
/// `octant` counts eighth turns.
pub(in crate::saved_native_reader) fn around(
    wall_placement: u32,
    bounds: [f32; 4],
    at: [f32; 2],
    octant: i32,
) -> WallSides {
    let (needed, free) = wanted(wall_placement);
    let mut sides = WallSides::default();
    if (needed, free) == (0, 0) {
        return sides;
    }
    let [front_left, back_left, back_right, front_right] =
        corners(bounds, needed & BACK != 0, at, octant);
    // Both diagonals start at a back corner and cross the box to the front.
    let across = |from: [f32; 2], to: [f32; 2], way: f32| {
        let [x, z] = [to[0] - from[0], to[1] - from[1]];
        [to[0] - way * z, to[1] + way * x]
    };
    let lines = [
        [back_left, front_left],
        [back_right, back_left],
        [front_right, back_right],
        [front_left, front_right],
        [across(back_right, front_right, 1.), back_right],
        [back_left, across(back_left, front_left, -1.)],
    ];
    for (side, [from, to]) in lines.into_iter().enumerate() {
        let [needs, frees] = [needed, free >> 6].map(|word| word & 1 << side != 0);
        if !needs && !frees {
            continue;
        }
        for edge in side_edges(from, to) {
            if needs {
                let distance = distance(edge, from);
                sides.needed.push(Needed { edge, distance });
            }
            if frees {
                sides.free.push(edge);
            }
        }
    }
    sides
}

/// Front left, back left, back right and front right corner of the box on
/// the lot. It is at least half a tile wide and deep. With a wall behind it
/// a shallow object grows only away from the wall.
fn corners(
    [low_x, low_z, high_x, high_z]: [f32; 4],
    keeps_back: bool,
    at: [f32; 2],
    octant: i32,
) -> [[f32; 2]; 4] {
    let missing = [high_x - low_x, high_z - low_z].map(|size| (0.5 - size).max(0.));
    let behind = if keeps_back { 0. } else { missing[1] * 0.5 };
    let [low_x, high_x] = [low_x - missing[0] * 0.5, high_x + missing[0] * 0.5];
    let [low_z, high_z] = [low_z - behind, high_z + missing[1] - behind];
    let (sin, cos) = (octant as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
    [
        [low_x, high_z],
        [low_x, low_z],
        [high_x, low_z],
        [high_x, high_z],
    ]
    .map(|[x, z]| [at[0] + x * cos + z * sin, at[1] + z * cos - x * sin])
}

/// Distance of a point from the line through an edge.
fn distance([from, to]: Edge, [x, z]: [f32; 2]) -> f32 {
    let [dx, dz] = [to[0] - from[0], to[1] - from[1]].map(|v| v as f32);
    let [x, z] = [x - from[0] as f32, z - from[1] as f32];
    (x * dz - z * dx).abs() / dx.hypot(dz)
}

/// The edges that a door, window, arch or gate opens. All of them need a
/// wall; its other sides are not asked about. `width` is the opening in
/// tiles. `None` for a product that needs a wall elsewhere than behind it,
/// which no installed one with a cut does.
pub(in crate::saved_native_reader) fn opened(
    wall_placement: u32,
    cuts: &[DirectedWallCutout],
    width: u32,
    at: [f32; 2],
    octant: i32,
) -> Option<WallSides> {
    if wanted(wall_placement).0 != BACK {
        return None;
    }
    let width = width.max(1);
    // Each tile has one row for either side of the wall.
    let needed = cuts.iter().step_by(2).zip(0..).map(|(cut, tile)| {
        let line = [cut.start, cut.end];
        let line = crate::save_handles::rotate_door_segment(line, octant, tile % width);
        let on_lot = |[x, z]: [f32; 2]| [x + at[0], z + at[1]].map(|v| v.round_ties_even() as i32);
        Needed {
            edge: line.map(on_lot),
            distance: 0.,
        }
    });
    Some(WallSides {
        needed: needed.collect(),
        free: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half a tile wide and a tenth deep, with its back at its own origin.
    const PICTURE: [f32; 4] = [-0.25, 0., 0.25, 0.1];

    /// The edges without their direction.
    fn plain(edges: impl IntoIterator<Item = Edge>) -> Vec<Edge> {
        let mut edges: Vec<_> = edges
            .into_iter()
            .map(|[a, b]| if a < b { [a, b] } else { [b, a] })
            .collect();
        edges.sort_unstable();
        edges
    }

    fn needed(sides: &WallSides) -> Vec<Edge> {
        plain(sides.needed.iter().map(|side| side.edge))
    }

    #[test]
    fn a_picture_needs_the_wall_behind_it() {
        for (octant, edge) in [
            (0, [[2, 3], [3, 3]]),
            (2, [[2, 3], [2, 4]]),
            (4, [[2, 3], [3, 3]]),
            (6, [[2, 3], [2, 4]]),
        ] {
            let at = if octant % 4 == 0 {
                [2.5, 3.]
            } else {
                [2., 3.5]
            };
            let sides = around(0x2_c002, PICTURE, at, octant);
            assert_eq!(needed(&sides), [edge], "octant {octant}");
            assert!(sides.needed[0].distance < 1e-5);
            assert!(sides.free.is_empty());
        }
    }

    #[test]
    fn a_picture_across_two_tiles_needs_both_walls() {
        let sides = around(BACK, [-0.5, 0., 0.5, 0.1], [3., 3.], 0);
        assert_eq!(needed(&sides), [[[2, 3], [3, 3]], [[3, 3], [4, 3]]]);
    }

    #[test]
    fn the_wall_behind_can_be_out_of_reach() {
        let sides = around(BACK, PICTURE, [2.5, 3.5], 0);
        assert!(sides.needed.iter().all(|side| side.distance > 0.2));
    }

    #[test]
    fn only_the_wall_word_asks_for_the_back() {
        let on_wall = around(ON_WALL, PICTURE, [2.5, 3.], 0);
        assert_eq!(on_wall, around(BACK, PICTURE, [2.5, 3.], 0));
        assert_eq!(around(0, PICTURE, [2.5, 3.], 0), WallSides::default());
    }

    #[test]
    fn free_sides_are_those_of_the_same_box() {
        // Left, back, right and front of a whole tile.
        let tile = [-0.5, -0.5, 0.5, 0.5];
        for (bit, edge) in [
            (0x40, [[2, 3], [2, 4]]),
            (0x80, [[2, 3], [3, 3]]),
            (0x100, [[3, 3], [3, 4]]),
            (0x200, [[2, 4], [3, 4]]),
            (0x400, [[2, 4], [3, 3]]),
            (0x800, [[2, 3], [3, 4]]),
        ] {
            let sides = around(bit, tile, [2.5, 3.5], 0);
            assert_eq!(plain(sides.free), [edge], "side {bit:#x}");
            assert!(sides.needed.is_empty());
        }
    }

    fn rows(tiles: i32) -> Vec<DirectedWallCutout> {
        let row = |start, end| DirectedWallCutout {
            start,
            end,
            storey: 0,
            mask_key_index: 0,
            mask: None,
        };
        (0..tiles)
            .flat_map(|tile| {
                let [a, b] = [tile as f32 - 0.5, tile as f32 + 0.5].map(|x| [x, -0.5]);
                [row(a, b), row(b, a)]
            })
            .collect()
    }

    #[test]
    fn a_wide_door_needs_a_wall_along_its_whole_opening() {
        let sides = opened(0xcc02, &rows(2), 2, [2.5, 3.5], 0).unwrap();
        assert_eq!(needed(&sides), [[[2, 3], [3, 3]], [[3, 3], [4, 3]]]);
        // The diagonals it would keep free as a picture do not count.
        assert!(sides.free.is_empty());
        let sides = opened(0xcc02, &rows(2), 2, [2.5, 3.5], 4).unwrap();
        assert_eq!(needed(&sides), [[[1, 4], [2, 4]], [[2, 4], [3, 4]]]);
    }

    #[test]
    fn a_door_turned_an_eighth_needs_a_diagonal_wall() {
        for (octant, edge) in [
            (1, [[2, 4], [3, 3]]),
            (3, [[2, 3], [3, 4]]),
            (5, [[2, 4], [3, 3]]),
            (7, [[2, 3], [3, 4]]),
        ] {
            let sides = opened(BACK, &rows(1), 1, [2.5, 3.5], octant).unwrap();
            assert_eq!(needed(&sides), [edge], "octant {octant}");
        }
    }

    #[test]
    fn an_opening_beside_the_object_is_not_known() {
        assert_eq!(opened(1, &rows(1), 1, [2.5, 3.5], 0), None);
    }
}
