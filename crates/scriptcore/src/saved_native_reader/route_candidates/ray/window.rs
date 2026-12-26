//! How a sight line continues through a window: the wall it meets, the
//! window box that must cover the hit, and the eye placed past the opening.
//! See `docs/scriptcore/World.md`, «Окна на пути взгляда».

type Point = [f32; 3];
type Flat = [f32; 2];

/// Distance the new eye keeps from the wall plane, measured across it.
const PAST_WALL: f32 = 0.2;
/// The sides and diagonals of a tile, as offsets of their ends from the
/// tile's corner, in the order and direction TS3W lists them.
const TILE_WALLS: [[Flat; 2]; 6] = [
    [[1., 0.], [0., 0.]],
    [[0., 0.], [0., 1.]],
    [[0., 1.], [1., 1.]],
    [[1., 1.], [1., 0.]],
    [[0., 1.], [1., 0.]],
    [[1., 1.], [0., 0.]],
];

/// The squared 2D distance from a point to a wall, with the same single
/// precision steps TS3W takes, so that near ties break as they do there.
fn squared_distance(point: Flat, [a, b]: [Flat; 2]) -> f32 {
    let along = [b[0] - a[0], b[1] - a[1]];
    let to_a = [a[0] - point[0], a[1] - point[1]];
    let to_b = [b[0] - point[0], b[1] - point[1]];
    if along[1] * to_a[1] + along[0] * to_a[0] > 0. {
        to_a[1] * to_a[1] + to_a[0] * to_a[0]
    } else if to_b[1] * along[1] + to_b[0] * along[0] < 0. {
        to_b[1] * to_b[1] + to_b[0] * to_b[0]
    } else {
        let cross = along[0] * to_a[1] - along[1] * to_a[0];
        cross / (along[1] * along[1] + along[0] * along[0]) * cross
    }
}

/// The side of the wall the point lies on: positive when TS3W swaps the
/// wall's ends.
fn side(point: Flat, [a, b]: [Flat; 2]) -> f32 {
    (b[0] - point[0]) * (a[1] - point[1]) - (b[1] - point[1]) * (a[0] - point[0])
}

/// A vertex of a lot wall graph: its lot-local tile corner and level.
pub(super) type Vertex = ([f32; 2], i32);
/// The edges of the two wall maps of a lot, in the order TS3W searches them.
pub(super) type Walls = [Vec<[Vertex; 2]>; 2];

/// Bucket counts the hash set of the wall search grows through.
const BUCKETS: [usize; 5] = [2, 5, 11, 23, 47];

/// The order in which TS3W walks a set of walls inserted one after another,
/// each from its first end on `level`: chained buckets that a wall enters at
/// the front, grown when there are more walls than buckets. Growing takes
/// the walls over bucket by bucket from the front, which turns the order of
/// those that stay together around.
fn set_order(inserted: &[[Flat; 2]], level: i32) -> Vec<[Flat; 2]> {
    let hash = |[a, b]: &[Flat; 2]| {
        let [ax, az, bx, bz] = [a[0], a[1], b[0], b[1]].map(|v| v as i32);
        ((level * 200 + bx + ax) * 100 + bz + az) as u32 as usize
    };
    let mut buckets: Vec<Vec<[Flat; 2]>> = Vec::new();
    let mut count = 0;
    for wall in inserted {
        if buckets.iter().flatten().any(|known| known == wall) {
            continue;
        }
        count += 1;
        if count > buckets.len() {
            // A tile has six walls and its corner at most eight per map.
            let size = BUCKETS.into_iter().find(|&size| size >= count);
            let mut grown = vec![Vec::new(); size.unwrap_or(97)];
            let length = grown.len();
            for moved in buckets.into_iter().flatten() {
                grown[hash(&moved) % length].insert(0, moved);
            }
            buckets = grown;
        }
        let bucket = hash(wall) % buckets.len();
        buckets[bucket].insert(0, *wall);
    }
    buckets.into_iter().flatten().collect()
}

/// The walls TS3W's search takes part with at a point: the graph edges on
/// the sides and diagonals of the point's tile, each with its ends in the
/// order TS3W lists them, and every graph edge at the tile corner nearest
/// the point, starting at that corner. A map keeps the edges at a corner
/// turning from west (-X) through south (+Z), whatever the order they
/// were built in.
fn search_walls(point: Flat, level: i32, graph: &Walls) -> Vec<[Flat; 2]> {
    let tile = point.map(f32::floor);
    let corner = point.map(|v| (v + 0.5).floor());
    let joined = |a: Vertex, b: Vertex| {
        graph
            .iter()
            .flatten()
            .any(|&[c, d]| (a == c && b == d) || (a == d && b == c))
    };
    let mut walls: Vec<_> = TILE_WALLS
        .iter()
        .map(|offsets| offsets.map(|[x, z]| [tile[0] + x, tile[1] + z]))
        .filter(|&[a, b]| joined((a, level), (b, level)))
        .collect();
    // West comes first: the step in z enters negated, and the
    // arctangent of a negative zero over a negative number is minus pi.
    let angle = |[a, b]: &[Flat; 2]| (-(b[1] - a[1])).atan2(b[0] - a[0]);
    for map in graph {
        let mut at_corner = Vec::new();
        for &[first, second] in map {
            if first == (corner, level) {
                at_corner.push([corner, second.0]);
            }
            if second == (corner, level) {
                at_corner.push([corner, first.0]);
            }
        }
        at_corner.sort_by(|a, b| angle(a).total_cmp(&angle(b)));
        walls.extend(at_corner);
    }
    walls
}

/// The wall TS3W finds at a lot-local point on `level`, among the edges
/// `graph` of the lot's two wall maps, with ends ordered so that the point
/// lies on the side TS3W expects. `None` when the search finds no wall
/// there; TS3W then searches the level below.
///
/// TS3W takes the strictly nearest of [`search_walls`] in the order of a
/// hash set ([`set_order`]) and swaps a wall's ends when the point lies to
/// its right.
pub(super) fn nearest_wall(point: Flat, level: i32, graph: &Walls) -> Option<[Flat; 2]> {
    let mut nearest = (f32::MAX, None);
    for wall in set_order(&search_walls(point, level, graph), level) {
        let distance = squared_distance(point, wall);
        if distance < nearest.0 {
            nearest = (distance, Some(wall));
        }
    }
    let [a, b] = nearest.1?;
    Some(if side(point, [a, b]) > 0. {
        [b, a]
    } else {
        [a, b]
    })
}

/// The point of the wall line that the window box must cover: the hit
/// projected from the first end along the wall, with the projection scaled
/// by the wall's length as TS3W scales it.
pub(super) fn wall_point([a, b]: [Flat; 2], hit: Flat) -> Flat {
    let along = [b[0] - a[0], b[1] - a[1]];
    let length = (along[0] * along[0] + along[1] * along[1]).sqrt();
    let unit = along.map(|d| d / length);
    let s = ((hit[0] - a[0]) * unit[0] + (hit[1] - a[1]) * unit[1]) * length;
    [a[0] + s * unit[0], a[1] + s * unit[1]]
}

/// The axis-aligned lot-local box around a model's bounds placed with the
/// given lot-local axes (`x`, up, `z`) at `origin`.
pub(super) fn placed_box(bounds: [Point; 2], axes: [Point; 3], origin: Point) -> [Point; 2] {
    let mut placed = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for corner in 0..8 {
        let local: Point = std::array::from_fn(|i| bounds[(corner >> i) & 1][i]);
        for axis in 0..3 {
            let value = origin[axis]
                + axes[0][axis] * local[0]
                + axes[1][axis] * local[1]
                + axes[2][axis] * local[2];
            placed[0][axis] = placed[0][axis].min(value);
            placed[1][axis] = placed[1][axis].max(value);
        }
    }
    placed
}

/// Whether the box covers the wall point at the hit's height, bounds
/// included.
pub(super) fn covers([low, high]: [Point; 2], [x, z]: Flat, y: f32) -> bool {
    (low[1]..=high[1]).contains(&y)
        && (low[0]..=high[0]).contains(&x)
        && (low[2]..=high[2]).contains(&z)
}

/// How far inside an object's box or area TS3W starts the tiles it lists
/// the object on.
const TILE_INSET: f32 = 0.025;
/// OpenHood may compute a bound this much off the one TS3W does, so a bound
/// this close to a tile edge leaves the tile beside the edge in doubt.
pub(super) const TILE_DOUBT: f32 = 1e-3;

/// The tile whose object list TS3W searches for a wall with ordered ends:
/// the tile on the side of the point, or the tile a diagonal crosses.
pub(super) fn wall_tile([a, b]: [Flat; 2]) -> [i32; 2] {
    let [ax, az] = a.map(|v| v as i32);
    let [bx, bz] = b.map(|v| v as i32);
    match (bz.cmp(&az), bx.cmp(&ax)) {
        (std::cmp::Ordering::Equal, std::cmp::Ordering::Greater) => [ax, az],
        (std::cmp::Ordering::Equal, _) => [bx, bz - 1],
        (std::cmp::Ordering::Less, std::cmp::Ordering::Less) => [bx, bz],
        (std::cmp::Ordering::Less, _) => [ax, bz],
        (std::cmp::Ordering::Greater, std::cmp::Ordering::Greater) => [ax, az],
        (std::cmp::Ordering::Greater, std::cmp::Ordering::Less) => [bx, az],
        (std::cmp::Ordering::Greater, std::cmp::Ordering::Equal) => [ax - 1, az],
    }
}

/// The tiles TS3W lists a span along one axis on: from `first` up to but
/// not including `end`, each between its lowest and highest possible value.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    first: [i32; 2],
    end: [i32; 2],
}

impl Span {
    /// `None` when a bound is no number line position, as in the turned box
    /// of a model without geometry.
    fn new(low: f32, high: f32, doubt: f32) -> Option<Self> {
        let [low, high] = [low + TILE_INSET, high - TILE_INSET];
        (low.is_finite() && high.is_finite()).then(|| Self {
            first: [low - doubt, low + doubt].map(|v| v.floor() as i32),
            end: [high - doubt, high + doubt].map(|v| v.ceil() as i32),
        })
    }

    /// The span of a model box, which takes at least one tile.
    fn widened(self) -> Self {
        let [low, high] = self.first;
        let certain = if low == high { low + 1 } else { i32::MIN };
        Self {
            first: self.first,
            end: [self.end[0].max(certain), self.end[1].max(high + 1)],
        }
    }
}

/// A rectangle of tiles `[x, z, end x, end z]` and the levels it is on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tiles {
    rect: Option<[i32; 4]>,
    levels: [i32; 2],
}

impl Tiles {
    /// Grows the rectangle around another one. An empty one adds nothing.
    fn add(&mut self, [x, z, end_x, end_z]: [i32; 4]) -> bool {
        if x >= end_x || z >= end_z {
            return false;
        }
        self.rect = Some(match self.rect {
            Some([a, b, c, d]) => [a.min(x), b.min(z), c.max(end_x), d.max(end_z)],
            None => [x, z, end_x, end_z],
        });
        true
    }

    fn add_level(&mut self, level: i32) {
        self.levels = [self.levels[0].min(level), self.levels[1].max(level)];
    }

    fn holds(&self, [x, z]: [i32; 2], level: i32) -> bool {
        self.rect.is_some_and(|[a, b, c, d]| {
            (a..c).contains(&x)
                && (b..d).contains(&z)
                && (self.levels[0]..=self.levels[1]).contains(&level)
        })
    }
}

/// Whether a lot's object list of one tile and level holds an object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Listing {
    Listed,
    /// It may or may not be listed there.
    Doubtful,
    Absent,
}

/// The ground plan of an object, from which TS3W works out the tile lists
/// it goes into. Everything is in the lot frame.
#[derive(Debug)]
pub(super) struct Extent {
    /// The object's Location.
    pub(super) home: (Flat, i32),
    /// `[min, max]` in X and Z of the model box, if it has a model.
    pub(super) model: Option<[Flat; 2]>,
    /// Outlines of its areas with their level offsets.
    pub(super) areas: Vec<(Vec<Flat>, i8)>,
    /// An outline a script gave it. TS3W lists the object by it from its
    /// next registration on, which OpenHood does not follow.
    pub(super) contour: Option<(Vec<Flat>, i8)>,
    /// Levels above the lowest one its catalog stretches it over, `None`
    /// when the catalog cannot be read.
    pub(super) raised: Option<i32>,
    /// How far the bounds may lie from those TS3W computes.
    pub(super) doubt: f32,
}

impl Extent {
    /// Whether TS3W lists the object on `tile` at `level`. It lists the
    /// object on one rectangle around the tiles under its model box, or the
    /// tile it stands on without a model, and the tiles under each of its
    /// areas. The levels go from the lowest to the highest of its own and
    /// those of its areas, and further up when the catalog says so.
    pub(super) fn listing(&self, tile: [i32; 2], level: i32) -> Listing {
        let (home, home_level) = self.home;
        let mut sure = Tiles {
            rect: None,
            levels: [home_level; 2],
        };
        let mut possible = sure;
        match self.model {
            // The box of a model without geometry lies on no tile.
            Some([low, high]) if low[0] > high[0] || low[1] > high[1] => {}
            Some([low, high]) => {
                let spans = [0, 1].map(|i| Span::new(low[i], high[i], self.doubt));
                let [Some(x), Some(z)] = spans else {
                    return Listing::Doubtful;
                };
                let [x, z] = [x.widened(), z.widened()];
                sure.add([x.first[1], z.first[1], x.end[0], z.end[0]]);
                possible.add([x.first[0], z.first[0], x.end[1], z.end[1]]);
            }
            None => {
                let [x, z] = home.map(|v| v.floor() as i32);
                sure.add([x, z, x + 1, z + 1]);
                possible.add([x, z, x + 1, z + 1]);
            }
        }
        let areas = self.areas.iter().map(|area| (area, true));
        let contour = self.contour.iter().map(|area| (area, false));
        for ((points, offset), registered) in areas.chain(contour) {
            let Some(&first) = points.first() else {
                continue;
            };
            let [low, high] = points.iter().fold([first; 2], |[low, high], p| {
                [
                    [low[0].min(p[0]), low[1].min(p[1])],
                    [high[0].max(p[0]), high[1].max(p[1])],
                ]
            });
            let spans = [0, 1].map(|i| Span::new(low[i], high[i], self.doubt));
            let [Some(x), Some(z)] = spans else {
                return Listing::Doubtful;
            };
            let at = home_level + i32::from(*offset);
            if registered && sure.add([x.first[1], z.first[1], x.end[0], z.end[0]]) {
                sure.add_level(at);
            }
            if possible.add([x.first[0], z.first[0], x.end[1], z.end[1]]) {
                possible.add_level(at);
            }
        }
        let [sure_low, possible_low] = [sure.levels[0], possible.levels[0]];
        sure.add_level(possible_low.saturating_add(self.raised.unwrap_or(0)));
        possible.add_level(sure_low.saturating_add(self.raised.unwrap_or(i32::MAX)));
        if sure.holds(tile, level) {
            Listing::Listed
        } else if possible.holds(tile, level) {
            Listing::Doubtful
        } else {
            Listing::Absent
        }
    }
}

/// Where a catalogued object of the lot stands for the window test.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Placement {
    /// Its lot-local window box.
    Box([Point; 2]),
    /// It has a pose, but its box cannot be built, for this reason.
    Unbuildable(&'static str),
    /// It has no world pose and may stand anywhere.
    Unplaced,
}

/// An object the wall tile may list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Candidate {
    pub(super) guid: u64,
    pub(super) placement: Placement,
    pub(super) listing: Listing,
}

/// The window TS3W tests at a wall point: the first catalog window in the
/// wall tile's object list, which passes the line when its box covers the
/// point at the hit's height. `Ok(Some(window))` passes the line,
/// `Ok(None)` ends it.
///
/// `objects` go in the order they entered the lists. A window that the tile
/// may or may not list decides only when the answer is the same without it.
///
/// `is_window` answers for an object with a pose (`true`) or without one;
/// its error is a refusal it has already recorded (`Err(None)`). It is
/// asked only about objects the tile may list.
pub(super) fn tile_window<E>(
    point: Flat,
    y: f32,
    objects: &[Candidate],
    mut is_window: impl FnMut(u64, bool) -> Result<bool, E>,
) -> Result<Option<u64>, Option<(&'static str, u64)>> {
    let mut doubtful = Vec::new();
    let mut listed = None;
    for object in objects {
        let guid = object.guid;
        if object.listing == Listing::Absent
            || !is_window(guid, object.placement != Placement::Unplaced).map_err(|_| None)?
        {
            continue;
        }
        let covered = match object.placement {
            Placement::Box(placed) => covers(placed, point, y),
            Placement::Unbuildable(reason) => return Err(Some((reason, guid))),
            Placement::Unplaced => return Err(Some(("window without pose", guid))),
        };
        if object.listing == Listing::Listed {
            listed = covered.then_some(guid);
            break;
        }
        doubtful.push((guid, covered));
    }
    match doubtful.iter().find(|w| w.1 != listed.is_some()) {
        Some(&(guid, _)) => Err(Some(("window tile", guid))),
        None => Ok(listed),
    }
}

fn normalised(v: Point) -> (Point, f32) {
    let inverse = 1. / (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (v.map(|c| c * inverse), inverse)
}

/// The eye placed past the wall: from the hit along the line of sight, far
/// enough to clear [`PAST_WALL`] across the wall line. `None` when that
/// point lies beyond the goal. Along a line parallel to the wall TS3W
/// divides by zero and keeps the point it gets, which is no number; such an
/// eye meets nothing.
pub(super) fn eye_past(wall: Point, eye: Point, goal: Point, hit: Point) -> Option<Point> {
    let (along, _) = normalised(wall);
    let (view, inverse) = normalised(std::array::from_fn(|i| goal[i] - eye[i]));
    let across = [
        view[1] * along[2] - view[2] * along[1],
        view[2] * along[0] - view[0] * along[2],
        view[0] * along[1] - view[1] * along[0],
    ];
    let reach =
        PAST_WALL / (across[0] * across[0] + across[1] * across[1] + across[2] * across[2]).sqrt();
    if !reach.is_finite() {
        return Some([f32::NAN; 3]);
    }
    let travelled = std::array::from_fn::<f32, 3, _>(|i| hit[i] - eye[i]);
    let fraction =
        (travelled[0] * travelled[0] + travelled[1] * travelled[1] + travelled[2] * travelled[2])
            .sqrt()
            * inverse;
    if fraction + reach * inverse > 1. {
        return None;
    }
    Some(std::array::from_fn(|i| hit[i] + reach * view[i]))
}

#[cfg(test)]
mod tests {
    /// The search on level 0 of a graph that holds just `walls` there.
    fn nearest<const N: usize>(point: Flat, walls: [[Flat; 2]; N]) -> Option<[Flat; 2]> {
        let graph = walls.iter().map(|ends| ends.map(|end| (end, 0))).collect();
        nearest_wall(point, 0, &[graph, Vec::new()])
    }

    #[test]
    fn the_search_reads_only_graph_edges_of_its_level() {
        let side = [([17., 3.], 0), ([18., 3.], 0)];
        let point = [17.05, 2.9];
        assert_eq!(
            nearest_wall(point, 0, &[vec![side], vec![]]),
            Some([[18., 3.], [17., 3.]])
        );
        // A nearer side of the tile in either wall map wins.
        let nearer = [([17., 2.], 0), ([17., 3.], 0)];
        assert_eq!(
            nearest_wall(point, 0, &[vec![side], vec![nearer]]),
            Some([[17., 3.], [17., 2.]])
        );
        // Edges of another level, or away from the tile and its corner,
        // take no part.
        let upper = [([17., 2.], 1), ([17., 3.], 1)];
        let away = [([15., 2.], 0), ([15., 3.], 0)];
        assert_eq!(
            nearest_wall(point, 0, &[vec![side, upper, away], vec![]]),
            Some([[18., 3.], [17., 3.]])
        );
        assert_eq!(
            nearest_wall(point, 1, &[vec![side, upper], vec![]]),
            Some([[17., 3.], [17., 2.]])
        );
        assert_eq!(nearest_wall(point, 0, &[vec![away], vec![]]), None);
        // An edge at the corner that leaves the level still starts there.
        let stair = [([17., 3.], 0), ([17., 2.], 1)];
        assert_eq!(
            nearest_wall(point, 0, &[vec![stair], vec![]]),
            Some([[17., 3.], [17., 2.]])
        );
    }

    use super::*;

    #[test]
    fn the_nearest_wall_borders_the_tile_and_faces_the_point() {
        // The walls around the `walk-ad` hit, in lot tiles.
        let walls = [
            [[16., 4.], [17., 4.]],
            [[17., 3.], [17., 4.]],
            [[17., 3.], [18., 3.]],
            [[18., 3.], [19., 3.]],
        ];
        assert_eq!(
            nearest([17.124, 3.075], walls),
            Some([[17., 3.], [18., 3.]])
        );
        assert_eq!(
            nearest([17.124, 2.925], walls),
            Some([[18., 3.], [17., 3.]])
        );
        // Two sides of the tile equally near: the order of the hash set
        // decides.
        assert_eq!(nearest([17.5, 3.5], walls), Some([[17., 3.], [18., 3.]]));
        // Only walls around the tile and at its nearest corner count;
        // without one the level below is searched.
        assert_eq!(nearest([14.5, 3.2], walls), None);
        assert_eq!(nearest([14.5, 3.2], []), None);
        assert_eq!(nearest([15.6, 3.6], walls), Some([[17., 4.], [16., 4.]]));
        // Halfway between two corners the higher one counts.
        assert_eq!(nearest([15.5, 3.5], walls), Some([[17., 4.], [16., 4.]]));
        // A diagonal counts as a side of its tile.
        assert_eq!(
            nearest([0.45, 0.6], [[[1., 1.], [0., 0.]]]),
            Some([[0., 0.], [1., 1.]])
        );
    }

    #[test]
    fn a_wall_at_the_nearest_corner_takes_part_in_the_search() {
        // The `walk-ag` hit beside a corner: the side of the tile is a
        // little nearer than the wall that only meets its corner.
        let walls = [
            [[16., 4.], [17., 4.]],
            [[15., 4.], [16., 4.]],
            [[17., 3.], [17., 4.]],
            [[18., 3.], [19., 3.]],
            [[17., 3.], [18., 3.]],
        ];
        assert_eq!(
            nearest([17.000_061, 2.937_622], walls),
            Some([[18., 3.], [17., 3.]])
        );
        // The scout-e hit at the end of a wall that meets the corner:
        // both walls there are equally near, and the one along the line
        // comes first in the hash set.
        assert_eq!(
            nearest([16.987_61, 3.], walls),
            Some([[17., 3.], [18., 3.]])
        );
        // A corner wall farther than the side does not matter.
        let side = [[1., 0.], [1., 1.]];
        let corner = [[1., 1.], [0., 1.]];
        assert_eq!(
            nearest([1.05, 0.6], [side, corner]),
            Some([[1., 1.], [1., 0.]])
        );
        // A nearer one wins, and alone it is the only one.
        assert_eq!(
            nearest([1.05, 0.6], [[[2., 0.], [2., 1.]], [[1., 1.], [0., 2.]]]),
            Some([[1., 1.], [0., 2.]])
        );
        assert_eq!(nearest([1.05, 0.6], [corner]), Some([[1., 1.], [0., 1.]]));
        // On the wall line the ends stay as listed.
        assert_eq!(
            nearest([0., 0.3], [[[0., 0.], [0., 1.]]]),
            Some([[0., 0.], [0., 1.]])
        );
        // A hit just past a tile edge searches a tile without walls.
        assert_eq!(nearest([1.000_5, 0.7], [[[0., 0.], [1., 0.]]]), None);
        // Of two equally near walls in one bucket of the hash set the later
        // one comes first: at one corner that is the later one of the turn
        // from west through south, however the save stores them.
        let [west, east] = [[[4., 4.], [3., 3.]], [[4., 4.], [5., 3.]]];
        let found = Some([[3., 3.], [4., 4.]]);
        assert_eq!(nearest([4., 4.2], [west, east]), found);
        assert_eq!(nearest([4., 4.2], [east, west]), found);
        // The second map comes after the first one.
        let [west, east] = [west, east].map(|ends| ends.map(|end| (end, 0)));
        let maps = [vec![west], vec![east]];
        assert_eq!(
            nearest_wall([4., 4.2], 0, &maps),
            Some([[4., 4.], [5., 3.]])
        );
    }

    #[test]
    fn a_corner_lists_its_walls_from_west_through_south() {
        let turn = [
            [-1., 0.],
            [-1., 1.],
            [0., 1.],
            [1., 1.],
            [1., 0.],
            [1., -1.],
            [0., -1.],
            [-1., -1.],
        ];
        let walls = turn.map(|[x, z]| [[4., 4.], [4. + x, 4. + z]]);
        let mut stored: Vec<_> = walls.map(|ends| ends.map(|end| (end, 0))).into();
        stored.reverse();
        stored[3].reverse();
        let found = search_walls([4.2, 4.2], 0, &[stored, Vec::new()]);
        // The tile's own sides and diagonal come before the corner.
        assert_eq!(found[found.len() - 8..], walls);
    }

    #[test]
    fn a_wall_set_walks_its_buckets_from_the_wall_entered_last() {
        // A wall that goes on past the corner: both parts share a bucket.
        let up = [[6., 15.], [6., 16.]];
        let down = [[6., 15.], [6., 14.]];
        assert_eq!(set_order(&[up, down], 1), [down, up]);
        assert_eq!(set_order(&[up, down, up], 1), [down, up]);
        // The third wall makes the set grow to five buckets.
        let left = [[6., 15.], [5., 15.]];
        assert_eq!(set_order(&[up, down, left], 1), [left, up, down]);
        // Growing turns the walls that stay together around.
        let slant = [[6., 15.], [7., 14.]];
        let other = [[6., 15.], [5., 14.]];
        assert_eq!(set_order(&[slant, other], 1), [other, slant]);
        assert_eq!(set_order(&[slant, other, left], 1), [left, slant, other]);
        // The live sight line of the ground floor window met the end of two
        // walls at once.
        assert_eq!(nearest([5.939_209, 15.], [up, down]), Some(up));
    }

    #[test]
    fn the_distance_to_a_wall_is_measured_as_ts3w_measures_it() {
        let side = [[17., 3.], [18., 3.]];
        let corner = [[17., 3.], [17., 4.]];
        let point = [17.000_061, 2.937_622];
        assert!(squared_distance(point, side) < squared_distance(point, corner));
        assert_eq!(squared_distance([0.5, 0.5], [[1., 0.], [0., 0.]]), 0.25);
        assert_eq!(squared_distance([-1., 0.], [[0., 0.], [1., 0.]]), 1.);
        assert_eq!(squared_distance([3., 1.], [[0., 0.], [1., 0.]]), 5.);
    }

    #[test]
    fn the_wall_point_scales_the_projection_by_the_wall_length() {
        assert_eq!(
            wall_point([[17., 3.], [18., 3.]], [17.124, 3.075]),
            [17.124, 3.]
        );
        let [x, z] = wall_point([[0., 0.], [1., 1.]], [1., 0.]);
        assert!((x - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert!((z - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    }

    #[test]
    fn a_window_box_covers_only_its_own_span_of_the_wall() {
        // The two-tile window beside the `walk-ad` hit.
        let bounds = [[-0.373, 0.861, -0.657], [1.372, 2.609, -0.334]];
        let axes = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let placed = placed_box(bounds, axes, [18.5, -0.003, 3.5]);
        assert_eq!(placed[0][0], 18.127);
        assert!((placed[1][2] - 3.166).abs() < 1e-6);
        assert!(!covers(placed, [17.124, 3.], 1.48));
        assert!(covers(placed, [18.5, 3.], 1.48));
        assert!(!covers(placed, [18.5, 3.], 0.5));
        // A quarter turn swaps the extents across the axes.
        let turned = [[0., 0., -1.], [0., 1., 0.], [1., 0., 0.]];
        let placed = placed_box(bounds, turned, [0.; 3]);
        assert_eq!(placed[0][0], -0.657);
        assert_eq!(placed[1][0], -0.334);
        assert_eq!(placed[0][2], -1.372);
        assert_eq!(placed[1][2], 0.373);
    }

    #[test]
    fn the_eye_moves_past_the_wall_along_the_line_unless_it_passes_the_goal() {
        let wall = [1., 0., 0.];
        let close = |a: Point, b: Point| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
        let eye = eye_past(wall, [0., 1., 1.], [0., 1., -1.], [0., 1., 0.075]);
        assert!(close(eye.unwrap(), [0., 1., -0.125]));
        // A slanted line travels farther to clear the same distance.
        let eye = eye_past(wall, [-1., 1., 1.], [1., 1., -1.], [-0.075, 1., 0.075]);
        let step = 0.2 / std::f32::consts::FRAC_1_SQRT_2;
        let along = step * std::f32::consts::FRAC_1_SQRT_2;
        assert!(close(eye.unwrap(), [-0.075 + along, 1., 0.075 - along]));
        let near = [0., 1., -0.05];
        assert_eq!(eye_past(wall, [0., 1., 1.], near, [0., 1., 0.075]), None);
        // Along the wall there is no crossing to clear.
        let eye = eye_past(wall, [0., 1., 0.], [3., 1., 0.], [1., 1., 0.]);
        assert!(eye.unwrap().iter().all(|v| v.is_nan()));
    }

    /// Objects 1–4 are windows, 9 is not, 5 has an unreadable catalog.
    fn kind(guid: u64, _: bool) -> Result<bool, ()> {
        match guid {
            1..=4 => Ok(true),
            5 => Err(()),
            _ => Ok(false),
        }
    }

    #[test]
    fn the_first_window_listed_on_the_tile_decides() {
        use Listing::{Absent, Doubtful, Listed};
        let over = Placement::Box([[18., 0.8, 2.8], [19.9, 2.6, 3.2]]);
        let beside = Placement::Box([[20., 0.8, 2.8], [21.9, 2.6, 3.2]]);
        let decide = |objects: &[(u64, Placement, Listing)]| {
            let objects: Vec<_> = objects
                .iter()
                .map(|&(guid, placement, listing)| Candidate {
                    guid,
                    placement,
                    listing,
                })
                .collect();
            tile_window([18.5, 3.], 1.5, &objects, kind)
        };
        assert_eq!(decide(&[(1, over, Listed)]), Ok(Some(1)));
        assert_eq!(decide(&[(1, beside, Listed)]), Ok(None));
        assert_eq!(decide(&[]), Ok(None));
        // Objects that are no windows or are not listed do not count.
        assert_eq!(decide(&[(9, over, Listed), (2, over, Absent)]), Ok(None));
        assert_eq!(decide(&[(1, over, Listed), (3, over, Listed)]), Ok(Some(1)));
        assert_eq!(
            decide(&[(2, beside, Doubtful), (1, over, Listed)]),
            Err(Some(("window tile", 2)))
        );
        let maybe = decide(&[(1, over, Doubtful)]);
        assert_eq!(maybe, Err(Some(("window tile", 1))));
        assert_eq!(decide(&[(2, beside, Doubtful)]), Ok(None));
        // A listed window without a box, or one without a pose, may
        // decide either way.
        let tilted = Placement::Unbuildable("window pose");
        assert_eq!(
            decide(&[(3, tilted, Doubtful)]),
            Err(Some(("window pose", 3)))
        );
        assert_eq!(
            decide(&[(4, Placement::Unplaced, Doubtful), (1, over, Listed)]),
            Err(Some(("window without pose", 4)))
        );
        assert_eq!(decide(&[(9, Placement::Unplaced, Doubtful)]), Ok(None));
        // An unreadable catalog is read only for an object the tile
        // may list.
        assert_eq!(decide(&[(5, over, Absent)]), Ok(None));
        assert_eq!(decide(&[(5, beside, Listed)]), Err(None));
        // Of two listed windows the one that entered first decides.
        let both = [(1, over, Listed), (2, beside, Listed)];
        assert_eq!(decide(&both), Ok(Some(1)));
        assert_eq!(decide(&[both[1], both[0]]), Ok(None));
        // What follows a listed window never matters.
        assert_eq!(decide(&[both[0], (2, beside, Doubtful)]), Ok(Some(1)));
        // Windows that may come first and pass alike leave no doubt.
        assert_eq!(decide(&[(3, over, Doubtful), both[0]]), Ok(Some(1)));
    }

    #[test]
    fn a_wall_lists_the_tile_on_the_side_of_its_point() {
        assert_eq!(wall_tile([[17., 3.], [18., 3.]]), [17, 3]);
        assert_eq!(wall_tile([[18., 3.], [17., 3.]]), [17, 2]);
        assert_eq!(wall_tile([[4., 16.], [4., 15.]]), [4, 15]);
        assert_eq!(wall_tile([[4., 15.], [4., 16.]]), [3, 15]);
        // A diagonal lists the tile it crosses.
        for diagonal in [
            [[1., 1.], [0., 0.]],
            [[0., 0.], [1., 1.]],
            [[0., 1.], [1., 0.]],
            [[1., 0.], [0., 1.]],
        ] {
            assert_eq!(wall_tile(diagonal), [0, 0]);
        }
    }

    /// An upright object on level 0 without areas.
    fn extent(home: Flat, model: Option<[Flat; 2]>) -> Extent {
        Extent {
            home: (home, 0),
            model,
            areas: Vec::new(),
            contour: None,
            raised: Some(0),
            doubt: TILE_DOUBT,
        }
    }

    /// The `walk-ah` window.
    fn walk_ah() -> Extent {
        let model = [[3.842_723, 15.127_823], [4.165_507, 16.873_123]];
        extent([4.004, 16.0], Some(model))
    }

    #[test]
    fn a_span_takes_the_tiles_it_reaches_further_into_than_the_inset() {
        let tiles = |low, high| {
            let span = Span::new(low, high, TILE_DOUBT).unwrap();
            (span.first, span.end)
        };
        assert_eq!(tiles(3.842_723, 4.165_507), ([3, 3], [5, 5]));
        assert_eq!(tiles(15.0, 16.0), ([15, 15], [16, 16]));
        assert_eq!(tiles(4.0, 4.01), ([4, 4], [4, 4]));
        // A bound beside the inset leaves the outer tile in doubt.
        assert_eq!(tiles(3.975_1, 4.5), ([3, 4], [5, 5]));
        assert_eq!(Span::new(f32::NAN, 4.5, TILE_DOUBT), None);
    }

    #[test]
    fn an_object_is_listed_under_its_box_on_its_own_level_only() {
        let window = walk_ah();
        assert_eq!(window.listing([4, 15], 0), Listing::Listed);
        assert_eq!(window.listing([3, 16], 0), Listing::Listed);
        for (tile, level) in [
            ([5, 15], 0),
            ([2, 14], 0),
            ([4, 17], 0),
            ([4, 15], -1),
            ([4, 15], 1),
        ] {
            assert_eq!(window.listing(tile, level), Listing::Absent, "{tile:?}");
        }
        // Without a model it is on the tile it stands on.
        let bare = extent([4.004, 16.0], None);
        assert_eq!(bare.listing([4, 16], 0), Listing::Listed);
        assert_eq!(bare.listing([4, 15], 0), Listing::Absent);
        // The empty box of a model without geometry lies on no tile.
        let empty = extent([4.004, 16.0], Some([[f32::MAX; 2], [f32::MIN; 2]]));
        assert_eq!(empty.listing([4, 16], 0), Listing::Absent);
        let endless = extent([4.; 2], Some([[f32::NEG_INFINITY; 2], [f32::INFINITY; 2]]));
        assert_eq!(endless.listing([4, 16], 0), Listing::Doubtful);
    }

    #[test]
    fn a_catalog_stretch_lists_an_object_on_the_levels_above() {
        let mut window = walk_ah();
        window.raised = Some(1);
        assert_eq!(window.listing([4, 15], 1), Listing::Listed);
        assert_eq!(window.listing([4, 15], 2), Listing::Absent);
        assert_eq!(window.listing([4, 15], -1), Listing::Absent);
        window.raised = None;
        assert_eq!(window.listing([4, 15], 0), Listing::Listed);
        assert_eq!(window.listing([4, 15], 1), Listing::Doubtful);
    }

    #[test]
    fn areas_add_their_tiles_and_levels_and_a_script_contour_may() {
        let area: Vec<Flat> = vec![[4.5, 17.5], [5.5, 17.5], [5.5, 18.5]];
        let with = |areas| Extent { areas, ..walk_ah() };
        let same = with(vec![(area.clone(), 0)]);
        assert_eq!(same.listing([5, 17], 0), Listing::Listed);
        // One rectangle goes around all of them.
        assert_eq!(same.listing([3, 18], 0), Listing::Listed);
        let above = with(vec![(area.clone(), 1)]);
        assert_eq!(above.listing([4, 16], 1), Listing::Listed);
        // One narrower than the inset adds neither tiles nor levels.
        let thin = with(vec![(vec![[5.0, 17.5], [5.02, 18.5]], 1)]);
        assert_eq!(thin.listing([5, 17], 0), Listing::Absent);
        assert_eq!(thin.listing([4, 15], 1), Listing::Absent);
        let edge = with(vec![(vec![[5.5, 16.975_2], [6.5, 18.5]], 0)]);
        assert_eq!(edge.listing([5, 17], 0), Listing::Listed);
        // The game takes the contour when it next registers the object.
        let script = Extent {
            contour: Some((area, 1)),
            ..walk_ah()
        };
        assert_eq!(script.listing([4, 15], 0), Listing::Listed);
        assert_eq!(script.listing([4, 15], 1), Listing::Doubtful);
        assert_eq!(script.listing([5, 17], 0), Listing::Doubtful);
    }
}
