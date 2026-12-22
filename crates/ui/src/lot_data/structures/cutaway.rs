//! The cutaway focus follows a grid path from the focus toward the eye.

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec3;
use oh_world::lot::{LotSpec, WallSpec};

type Point = [u32; 2];

struct Edge {
    wall: u32,
    ends: [Point; 2],
}

/// Only wall ids and endpoints are needed after the static mesh is built.
pub(super) struct WallGrid {
    size: Point,
    cell_size: f32,
    levels: BTreeMap<u32, Vec<Edge>>,
}

impl WallGrid {
    /// Keeps the walls that `cuts` allows to be cut away.
    pub(super) fn new(lot: &LotSpec, cuts: impl Fn(&WallSpec) -> bool) -> Self {
        let mut levels = BTreeMap::<_, Vec<_>>::new();
        for wall in lot.walls.iter().filter(|wall| cuts(wall)) {
            levels.entry(wall.level).or_default().push(Edge {
                wall: wall.id,
                ends: [wall.from, wall.to],
            });
        }
        Self {
            size: lot.size,
            cell_size: lot.cell_size,
            levels,
        }
    }

    pub(super) fn hidden(&self, level: u32, focus: [f32; 3], eye: [f32; 3]) -> BTreeSet<u32> {
        let Some(edges) = self.levels.get(&level) else {
            return BTreeSet::new();
        };
        let grid = |[x, y, z]: [f32; 3]| [x / self.cell_size, y, z / self.cell_size];
        let cells = trace(self.size, grid(focus), grid(eye));
        // The controller marks both endpoints of each crossing. Every edge
        // incident to either endpoint is cut, without further propagation.
        let ends: BTreeSet<_> = edges
            .iter()
            .filter(|e| crossed(&cells, e.ends))
            .flat_map(|e| e.ends)
            .collect();
        edges
            .iter()
            .filter(|e| e.ends.iter().any(|p| ends.contains(p)))
            .map(|e| e.wall)
            .collect()
    }
}

/// A diagonal belongs to one cell. A straight edge separates two marked
/// cells, except on the zero boundary where there is no preceding cell.
fn crossed(cells: &BTreeSet<Point>, [[x0, z0], [x1, z1]]: [Point; 2]) -> bool {
    let [x, z] = [x0.min(x1), z0.min(z1)];
    cells.contains(&[x, z])
        && match [x0.abs_diff(x1), z0.abs_diff(z1)] {
            [1, 1] => true,
            [0, 1] => x == 0 || cells.contains(&[x - 1, z]),
            [1, 0] => z == 0 || cells.contains(&[x, z - 1]),
            _ => false,
        }
}

/// Walk the wall grid (including its upper boundary row and column). The
/// accumulated error starts at the minor displacement. Ties advance that
/// coordinate first, with Z as the major axis for a diagonal path.
fn trace([width, depth]: Point, focus: [f32; 3], eye: [f32; 3]) -> BTreeSet<Point> {
    let mut cells = BTreeSet::new();
    let focus = Vec3::from(focus);
    let mut delta = Vec3::from(eye) - focus;
    if !delta.is_finite() || focus.x < 0. || focus.z < 0. {
        return cells;
    }
    if delta.y > 3. {
        delta *= 3. / delta.y;
    }
    let stop = focus + delta;
    let dxz = [delta.x, delta.z];
    let step = dxz.map(|d| i64::from(d > 0.) - i64::from(d < 0.));
    let mut cell = [0, 1].map(|i| [focus.x, focus.z][i].floor() as i64 - i64::from(step[i] < 0));
    let major = usize::from(delta.x.abs() <= delta.z.abs());
    let minor = 1 - major;
    let end = [stop.x, stop.z][major].floor() as i64;
    let mut error = dxz[minor].abs();
    while (0..=i64::from(width)).contains(&cell[0])
        && (0..=i64::from(depth)).contains(&cell[1])
        && if step[major] > 0 {
            cell[major] <= end
        } else {
            cell[major] >= end
        }
    {
        cells.insert(cell.map(|v| v as u32));
        if step[major] == 0 {
            break;
        }
        if error < dxz[major].abs() {
            cell[major] += step[major];
            error += dxz[minor].abs();
        } else {
            cell[minor] += step[minor];
            error -= dxz[major].abs();
        }
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_path_limits_the_rise_and_steps_toward_negative_coordinates() {
        let cells = |a, b| trace([12, 12], a, b).into_iter().collect::<Vec<_>>();
        assert_eq!(
            cells([2.5, 1., 3.25], [10.5, 13., 3.25]),
            [[2, 3], [3, 3], [4, 3]]
        );
        assert_eq!(cells([4.5, 1., 3.25], [2.5, 1., 3.25]), [[2, 3], [3, 3]]);
        assert_eq!(
            cells([2.5, 0., 2.5], [3.5, 0., 3.5]),
            [[2, 2], [3, 2], [3, 3], [4, 3]]
        );
        assert_eq!(cells([2.5, 1., 3.25], [2.5, 10., 3.25]), [[2, 3]]);
        assert!(cells([0., 0., 0.], [-1., 0., 0.]).is_empty());
        assert!(cells([0.; 3], [f32::NAN; 3]).is_empty());
    }

    #[test]
    fn focus_path_tests_diagonals_and_shared_edges_in_either_direction() {
        let cells = BTreeSet::from([[2, 3], [3, 3], [3, 4], [0, 0]]);
        for edge in [
            [[3, 3], [3, 4]],
            [[3, 4], [4, 4]],
            [[2, 3], [3, 4]],
            [[2, 4], [3, 3]],
            [[0, 0], [1, 0]],
            [[0, 0], [0, 1]],
        ] {
            assert!(crossed(&cells, edge));
            assert!(crossed(&cells, [edge[1], edge[0]]));
        }
        assert!(!crossed(&cells, [[2, 3], [2, 4]]));
        assert!(!crossed(&cells, [[2, 3], [3, 3]]));
        assert!(!crossed(&cells, [[2, 4], [3, 5]]));
    }
}
