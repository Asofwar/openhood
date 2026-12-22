//! Which wall ends are lowered: toward the camera, along the path to the focus, or all.

use std::collections::{BTreeMap, BTreeSet};

use glam::{Vec2, Vec3};

type Point = [u32; 2];

/// How the catalog wall of an edge takes part in the views that lower walls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::lot_data) struct WallClass {
    /// Category of the catalog wall: 0 ordinary, 1 deck, 2 attic, 3 frieze,
    /// 4 platform, 5 low wall, 6 pool or fountain.
    pub category: u32,
    /// The cutaway may lower the wall.
    pub cuts: bool,
}

impl WallClass {
    /// The low wall that a fence preset names.
    pub const LOW: Self = Self {
        category: 5,
        cuts: false,
    };

    /// Platform sides.
    pub const PLATFORM: Self = Self {
        category: 4,
        cuts: false,
    };

    /// Decks and platforms carry a floor and stay up even with walls down.
    pub fn lowers(self) -> bool {
        !matches!(self.category, 1 | 4)
    }

    /// Order in which the cutaway asks the categories for the neighbors of a vertex.
    fn rank(self) -> Option<u8> {
        match self.category {
            0 => Some(0),
            3 => Some(1),
            2 => Some(2),
            _ => None,
        }
    }

    /// Whether one end of the wall can be lower than the other.
    pub fn slopes(self) -> bool {
        self.rank().is_some()
    }
}

impl Default for WallClass {
    fn default() -> Self {
        Self {
            category: 0,
            cuts: true,
        }
    }
}

/// One wall as the cutaway sees it.
pub(super) struct Edge {
    pub wall: u32,
    pub level: u32,
    pub ends: [Point; 2],
    pub class: WallClass,
    /// Whether the front and back sides face a room.
    pub inside: [bool; 2],
}

impl Edge {
    /// Saved walls span one cell. Longer ones come from hand-written lots, have no
    /// neighbors at their middle and are lowered whole.
    fn long(&self) -> bool {
        let [a, b] = self.ends;
        a[0].abs_diff(b[0]).max(a[1].abs_diff(b[1])) > 1
    }
}

/// The camera of a cutaway frame.
#[derive(Clone, Copy)]
pub(in crate::lot_data) struct Gaze {
    pub eye: [f32; 3],
    /// Viewing direction; without it every wall counts as in front of the camera.
    pub direction: Option<[f32; 3]>,
    /// The point walls are opened toward, if any.
    pub focus: Option<[f32; 3]>,
}

impl Gaze {
    pub fn from_eye(eye: [f32; 3]) -> Self {
        Self {
            eye,
            direction: None,
            focus: None,
        }
    }
}

/// The walls whose ends the views lower, by level.
pub(super) struct WallGrid {
    size: Point,
    cell_size: f32,
    levels: BTreeMap<u32, Vec<Edge>>,
    /// Both ends of every wall that touches an outer wall, by level and wall, with
    /// whether they lie on one.
    outer: BTreeMap<(u32, u32), [bool; 2]>,
}

/// Whether the wall stands at full height at its `from` and `to` ends.
pub(super) type Raised = [bool; 2];

impl WallGrid {
    pub(super) fn new(size: Point, cell_size: f32, edges: impl Iterator<Item = Edge>) -> Self {
        let mut levels = BTreeMap::<_, Vec<_>>::new();
        for edge in edges {
            levels.entry(edge.level).or_default().push(edge);
        }
        let mut outer = BTreeMap::new();
        for (&level, edges) in &levels {
            // Two ordinary walls with the outdoors on a side make a point an outer one.
            let mut walls = BTreeMap::<Point, u32>::new();
            for edge in edges {
                if edge.class.category == 0 && edge.inside != [true; 2] {
                    for point in edge.ends {
                        *walls.entry(point).or_default() += 1;
                    }
                }
            }
            for edge in edges {
                let ends = edge
                    .ends
                    .map(|p| walls.get(&p).is_some_and(|&count| count >= 2));
                if ends != [false; 2] {
                    outer.insert((level, edge.wall), ends);
                }
            }
        }
        Self {
            size,
            cell_size,
            levels,
            outer,
        }
    }

    /// Whether a wall with these raised ends slopes down from a point of an outer wall.
    pub(super) fn slopes_from_outer_wall(&self, level: u32, wall: u32, raised: Raised) -> bool {
        let outer = self.outer.get(&(level, wall)).copied().unwrap_or_default();
        match raised {
            [true, false] => outer[0],
            [false, true] => outer[1],
            _ => false,
        }
    }

    fn edges(&self, level: u32) -> &[Edge] {
        self.levels.get(&level).map_or(&[], Vec::as_slice)
    }

    /// The walls that go down when all walls of `level` are lowered.
    pub(super) fn walls_down(&self, level: u32) -> BTreeMap<u32, Raised> {
        (self.edges(level).iter())
            .filter(|edge| edge.class.lowers())
            .map(|edge| (edge.wall, [false; 2]))
            .collect()
    }

    /// The walls with a lowered end in the cutaway of `level`.
    ///
    /// A wall between two rooms gives way always, and one with a room behind it when
    /// the camera is outside. That lowers grid points, not walls: a point stays up as
    /// long as a wall leads from it to a point that is up, so a wall slopes down from
    /// the walls that remain. The points around the focus path go down regardless.
    pub(super) fn cutaway(&self, level: u32, gaze: Gaze) -> BTreeMap<u32, Raised> {
        let edges = self.edges(level);
        let world = |[x, z]: Point| Vec2::new(x as f32, z as f32) * self.cell_size;
        let eye = Vec2::new(gaze.eye[0], gaze.eye[2]);
        let ahead = |point: Point| {
            gaze.direction
                .is_none_or(|[x, _, z]| (world(point) - eye).dot(Vec2::new(x, z)) > 0.)
        };
        let gives_way = |edge: &Edge| {
            let [from, to] = edge.ends.map(world);
            let front = (eye - from).dot((to - from).perp());
            edge.class.cuts
                && match edge.inside {
                    [true, true] => true,
                    [false, false] => false,
                    [_, back] => {
                        (if back { front > 0. } else { front < 0. })
                            && edge.ends.into_iter().any(ahead)
                    }
                }
        };
        let mut result = BTreeMap::new();
        let mut points = BTreeSet::new();
        for edge in edges.iter().filter(|edge| gives_way(edge)) {
            if edge.long() {
                result.insert(edge.wall, [false; 2]);
            } else {
                points.extend(edge.ends);
            }
        }
        let mut opened = BTreeSet::new();
        if let Some(focus) = gaze.focus {
            let grid = |[x, y, z]: [f32; 3]| [x / self.cell_size, y, z / self.cell_size];
            let cells = trace(self.size, grid(focus), grid(gaze.eye));
            let crossed = (edges.iter()).filter(|e| e.class.cuts && crossed(&cells, e.ends));
            opened.extend(crossed.flat_map(|e| e.ends).filter(|p| !points.contains(p)));
        }
        if points.is_empty() && opened.is_empty() {
            return result;
        }
        // The neighbors of a point come from the first category that has walls there.
        let mut neighbors: BTreeMap<Point, (u8, bool)> = BTreeMap::new();
        for edge in edges.iter().filter(|edge| !edge.long()) {
            let Some(rank) = edge.class.rank() else {
                continue;
            };
            let [a, b] = edge.ends;
            for (point, other) in [(a, b), (b, a)] {
                let held = !points.contains(&other);
                let entry = neighbors.entry(point).or_insert((rank, false));
                if rank < entry.0 {
                    *entry = (rank, held);
                } else if rank == entry.0 {
                    entry.1 |= held;
                }
            }
        }
        let up = |point: Point| {
            !opened.contains(&point)
                && (!points.contains(&point) || neighbors.get(&point).is_some_and(|n| n.1))
        };
        for edge in edges {
            let raised = edge.ends.map(up);
            if edge.class.slopes() && !edge.long() && raised != [true; 2] {
                result.insert(edge.wall, raised);
            }
        }
        result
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

    const UP: Raised = [true; 2];
    const DOWN: Raised = [false; 2];

    fn edge(wall: u32, from: Point, to: Point, inside: [bool; 2]) -> Edge {
        Edge {
            wall,
            level: 1,
            ends: [from, to],
            class: WallClass::default(),
            inside,
        }
    }

    /// The walls of a room over the cells `min..max`, numbered along the ring from
    /// `min`: +X, +Z, -X, -Z. The front of every wall faces the room.
    fn ring(first: u32, [x0, z0]: Point, [x1, z1]: Point) -> Vec<Edge> {
        let mut points = Vec::new();
        points.extend((x0..x1).map(|x| [x, z0]));
        points.extend((z0..z1).map(|z| [x1, z]));
        points.extend((x0 + 1..=x1).rev().map(|x| [x, z1]));
        points.extend((z0 + 1..=z1).rev().map(|z| [x0, z]));
        let next = points.iter().cycle().skip(1);
        (first..)
            .zip(points.iter().zip(next))
            .map(|(wall, (&from, &to))| edge(wall, from, to, [true, false]))
            .collect()
    }

    fn grid(edges: Vec<Edge>) -> WallGrid {
        WallGrid::new([20, 20], 1., edges.into_iter())
    }

    fn seen(edges: Vec<Edge>, eye: [f32; 3]) -> BTreeMap<u32, Raised> {
        grid(edges).cutaway(1, Gaze::from_eye(eye))
    }

    #[test]
    fn near_walls_go_down_and_slope_up_to_the_walls_that_stay() {
        // Seen from -Z: the row z = 5 is near, its corners belong to the side walls.
        let near = seen(ring(0, [5, 5], [8, 8]), [6.5, 9., -5.]);
        assert_eq!(
            near,
            BTreeMap::from([(0, [true, false]), (1, DOWN), (2, [false, true])])
        );
        // From inside the room nothing is in the way.
        assert!(seen(ring(0, [5, 5], [8, 8]), [6.5, 9., 6.5]).is_empty());
    }

    #[test]
    fn a_wall_slopes_from_an_outer_wall_where_two_walls_face_outdoors() {
        // A room with a partition from the middle of its near wall to one inside.
        let mut edges = ring(0, [5, 5], [8, 8]);
        edges.push(edge(50, [6, 5], [6, 6], [true; 2]));
        edges.push(edge(51, [6, 6], [6, 7], [true; 2]));
        // Outdoors, a single wall and a fence do not make a point an outer one.
        edges.push(edge(60, [12, 5], [13, 5], [false; 2]));
        edges.push(Edge {
            class: WallClass::LOW,
            ..edge(61, [12, 5], [12, 6], [false; 2])
        });
        let grid = grid(edges);
        let slopes = |wall, raised| grid.slopes_from_outer_wall(1, wall, raised);
        assert!(slopes(0, [true, false]) && slopes(0, [false, true]));
        assert!(!slopes(0, UP) && !slopes(0, DOWN));
        assert!(slopes(50, [true, false]) && !slopes(50, [false, true]));
        assert!(!slopes(51, [true, false]) && !slopes(51, [false, true]));
        assert!(!slopes(60, [true, false]) && !slopes(60, [false, true]));
        assert!(!grid.slopes_from_outer_wall(2, 0, [true, false]));
    }

    #[test]
    fn a_hollow_pillar_opens_only_its_near_corner() {
        let pillar = seen(ring(0, [5, 5], [6, 6]), [-5., 9., -5.]);
        // The corner (5, 5) is the start of wall 0 and the end of wall 3.
        assert_eq!(
            pillar,
            BTreeMap::from([(0, [false, true]), (3, [true, false])])
        );
    }

    #[test]
    fn a_wall_with_no_room_on_either_side_stays() {
        let porch = (0..4).map(|i| edge(i, [i + 3, 5], [i + 4, 5], [false; 2]));
        assert!(seen(porch.collect(), [5., 9., -5.]).is_empty());
    }

    #[test]
    fn a_partition_goes_down_except_where_it_meets_a_wall_that_stays() {
        // Two rooms side by side, parted along x = 7; the far wall is z = 8.
        let mut walls = ring(0, [5, 5], [9, 8]);
        walls.extend((0..3).map(|i| edge(100 + i, [7, 5 + i], [7, 6 + i], UP)));
        let near = seen(walls, [7.5, 9., -5.]);
        assert_eq!(near[&100], DOWN);
        assert_eq!(near[&101], DOWN);
        assert_eq!(near[&102], [false, true]);
    }

    #[test]
    fn walls_behind_the_camera_do_not_give_way() {
        let gaze = |direction| Gaze {
            direction: Some(direction),
            ..Gaze::from_eye([6.5, 9., 4.])
        };
        let walls = grid(ring(0, [5, 5], [8, 8]));
        assert!(!walls.cutaway(1, gaze([0., -1., 1.])).is_empty());
        assert!(walls.cutaway(1, gaze([0., -1., -1.])).is_empty());
    }

    #[test]
    fn walls_of_other_categories_keep_out_of_the_cutaway() {
        let mut walls = ring(0, [5, 5], [8, 8]);
        walls[1].class = WallClass::LOW;
        walls.push(Edge {
            class: WallClass::PLATFORM,
            ..edge(50, [6, 5], [6, 4], UP)
        });
        let walls = grid(walls);
        let near = walls.cutaway(1, Gaze::from_eye([6.5, 9., -5.]));
        // The low wall leaves the row open at both of its ends.
        assert_eq!(
            near,
            BTreeMap::from([(0, [true, false]), (2, [false, true])])
        );
        let down = walls.walls_down(1);
        assert_eq!(down.get(&1), Some(&DOWN));
        assert_eq!(down.get(&50), None);
        assert_eq!(down.len(), 12);
        assert!(walls.walls_down(2).is_empty());
    }

    #[test]
    fn the_focus_path_opens_a_gap_with_sloped_sides() {
        // A row without rooms along x = 5, looked through at z = 7.5.
        let row = (3..12).map(|z| edge(z, [5, z], [5, z + 1], [false; 2]));
        let walls = grid(row.collect());
        let gaze = Gaze {
            focus: Some([3.5, 0., 7.5]),
            ..Gaze::from_eye([9.5, 2., 7.5])
        };
        assert_eq!(
            walls.cutaway(1, gaze),
            BTreeMap::from([(6, [true, false]), (7, DOWN), (8, [false, true])])
        );
    }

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
