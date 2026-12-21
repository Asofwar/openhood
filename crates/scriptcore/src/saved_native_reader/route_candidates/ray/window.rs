//! How a sight line continues through a window: the wall it meets, the
//! window box that must cover the hit, and the eye placed past the opening.
//! See `docs/scriptcore/World.md`, «Окна на пути взгляда».

type Point = [f32; 3];
type Flat = [f32; 2];

/// Height above a level's floor up to which a point still counts as
/// standing on that level.
const LEVEL_SLACK: f32 = 0.075;
/// Distance the new eye keeps from the wall plane, measured across it.
const PAST_WALL: f32 = 0.2;
/// OpenHood takes the lot terrain from the world height map, so it accepts
/// an upper level only this far above that terrain plus the slack.
const TERRAIN_DOUBT: f32 = 0.5;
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

/// The level a lot-local point stands on: the highest level whose floor
/// lies below the point plus [`LEVEL_SLACK`]; without one, the lowest.
/// TS3W tests a level above the ground against the lot terrain only for
/// some lots, which are not told apart. So an upper level is taken when the
/// point is clearly above the terrain, and refused when the terrain could
/// reject it.
pub(super) fn point_level(
    [lowest, highest]: [i32; 2],
    y: f32,
    floor: impl Fn(i32) -> Option<f32>,
    terrain: Option<f32>,
) -> Result<i32, &'static str> {
    for level in (lowest..=highest).rev() {
        let height = floor(level).ok_or("floor height")?;
        if height >= y + LEVEL_SLACK {
            continue;
        }
        if level < 1 {
            return Ok(level);
        }
        let terrain = terrain.ok_or("wall level")? + LEVEL_SLACK;
        return if y - terrain >= TERRAIN_DOUBT {
            Ok(level)
        } else {
            Err("wall level")
        };
    }
    Ok(lowest)
}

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

/// How far OpenHood's sight hit may lie from the one TS3W computes. The hit
/// goes through world coordinates up to about 2000 m, where a single
/// precision step is about 1e-4 m.
const HIT_DOUBT: f32 = 1e-3;

/// The walls TS3W's search takes part with at a point: the graph edges on
/// the sides and diagonals of the point's tile, each with its ends in the
/// order TS3W lists them, and every graph edge at the tile corner nearest
/// the point, starting at that corner.
fn search_walls(point: Flat, level: i32, graph: &[[Vertex; 2]]) -> Vec<[Flat; 2]> {
    let tile = point.map(f32::floor);
    let corner = point.map(|v| (v + 0.5).floor());
    let joined = |a: Vertex, b: Vertex| {
        graph
            .iter()
            .any(|&[c, d]| (a == c && b == d) || (a == d && b == c))
    };
    let mut walls: Vec<[Flat; 2]> = TILE_WALLS
        .iter()
        .map(|offsets| offsets.map(|[x, z]| [tile[0] + x, tile[1] + z]))
        .filter(|&[a, b]| joined((a, level), (b, level)))
        .collect();
    for &[first, second] in graph {
        if first == (corner, level) {
            walls.push([corner, second.0]);
        }
        if second == (corner, level) {
            walls.push([corner, first.0]);
        }
    }
    walls
}

/// The walls TS3W may find at a lot-local point on `level`, among the
/// edges `graph` of the lot's two wall maps, with ends ordered so that the
/// point lies on the side TS3W expects. Empty when the search finds no
/// wall there; TS3W then searches the level below.
///
/// TS3W takes the strictly nearest of [`search_walls`] in the order of a
/// hash set and swaps a wall's ends when the point lies to its right. The
/// hit OpenHood computes may differ from TS3W's by [`HIT_DOUBT`], so every
/// wall that wins, ties included, for a point that far around the hit, or
/// that comes within the diagonal of that grid step of the winner, is
/// returned, with both
/// orders of its ends when the point may lie on its line. The caller must
/// reach the same answer with each of them. A point whose search may find
/// a wall or none refuses.
pub(super) fn nearest_walls(
    point: Flat,
    level: i32,
    graph: &[[Vertex; 2]],
) -> Result<Vec<[Flat; 2]>, &'static str> {
    let mut found: Vec<[Flat; 2]> = Vec::new();
    let mut empty = None;
    for dx in [-HIT_DOUBT, 0., HIT_DOUBT] {
        for dz in [-HIT_DOUBT, 0., HIT_DOUBT] {
            let near = [point[0] + dx, point[1] + dz];
            let walls = search_walls(near, level, graph);
            if *empty.get_or_insert(walls.is_empty()) != walls.is_empty() {
                return Err("wall search");
            }
            let reach = walls
                .iter()
                .map(|&wall| squared_distance(near, wall).sqrt())
                .fold(f32::INFINITY, f32::min)
                + HIT_DOUBT * std::f32::consts::SQRT_2;
            for [a, b] in walls {
                if squared_distance(near, [a, b]).sqrt() > reach {
                    continue;
                }
                let crossing = side(near, [a, b]);
                let length = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
                let mut orders = Vec::with_capacity(2);
                if crossing.abs() <= HIT_DOUBT * length || crossing <= 0. {
                    orders.push([a, b]);
                }
                if crossing.abs() <= HIT_DOUBT * length || crossing > 0. {
                    orders.push([b, a]);
                }
                for wall in orders {
                    if !found.contains(&wall) {
                        found.push(wall);
                    }
                }
            }
        }
    }
    found.sort_by(|a, b| {
        let key = |w: &[Flat; 2]| [w[0][0], w[0][1], w[1][0], w[1][1]];
        key(a)
            .iter()
            .zip(key(b).iter())
            .map(|(x, y)| x.total_cmp(y))
            .find(|order| order.is_ne())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(found)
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
/// OpenHood places an object by its world pose, not by the Location TS3W
/// reads, so a bound this close to a tile edge leaves the tile in doubt.
const TILE_DOUBT: f32 = 1e-3;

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

/// The tiles `[first, end)` along one axis that TS3W lists a span on, or
/// `None` when a bound lies too close to a tile edge to tell or is not a
/// number line position, as in the box of a model without geometry.
pub(super) fn tile_span(low: f32, high: f32) -> Option<[i32; 2]> {
    let [low, high] = [low + TILE_INSET, high - TILE_INSET];
    // An infinite or undefined bound is not clear of an edge either.
    let clear = |v: f32| (v - v.round()).abs() >= TILE_DOUBT;
    if !(clear(low) && clear(high)) {
        return None;
    }
    Some([low.floor() as i32, high.ceil() as i32])
}

/// Whether a lot's object list of one tile and level holds an object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Listing {
    Listed,
    /// It may or may not be listed there.
    Doubtful,
    Absent,
}

/// Whether TS3W lists an object on `tile` at `level`. It lists the object
/// on the tiles under its model box (lot-local `[min, max]` in X and Z,
/// or the tile under `home` without a model) and under each of its
/// `areas` (lot-local outlines with their level offsets), on the levels
/// from its own up to the highest offset. Its catalog may stretch it over
/// further levels above, which OpenHood does not read. TS3W also takes
/// areas from a third source OpenHood does not read, so a tile next to
/// the object's tiles may hold it too.
pub(super) fn listing(
    tile: [i32; 2],
    level: i32,
    (home, home_level): (Flat, i32),
    model: Option<[Flat; 2]>,
    areas: impl IntoIterator<Item = (Vec<Flat>, i8)>,
) -> Listing {
    let rect = match model {
        Some([low, high]) => {
            let (Some(x), Some(z)) = (tile_span(low[0], high[0]), tile_span(low[1], high[1]))
            else {
                return Listing::Doubtful;
            };
            [x, z].map(|[first, end]| [first, end.max(first + 1)])
        }
        None => home.map(|v| {
            let first = v.floor() as i32;
            [first, first + 1]
        }),
    };
    let mut rects = vec![rect];
    let mut levels = [home_level; 2];
    for (points, offset) in areas {
        let Some(&first) = points.first() else {
            continue;
        };
        let [low, high] = points.iter().fold([first; 2], |[low, high], p| {
            [
                [low[0].min(p[0]), low[1].min(p[1])],
                [high[0].max(p[0]), high[1].max(p[1])],
            ]
        });
        let (Some(x), Some(z)) = (tile_span(low[0], high[0]), tile_span(low[1], high[1])) else {
            return Listing::Doubtful;
        };
        if x[0] == x[1] || z[0] == z[1] {
            continue;
        }
        rects.push([x, z]);
        let at = home_level + i32::from(offset);
        levels = [levels[0].min(at), levels[1].max(at)];
    }
    let [x0, z0] = rects
        .iter()
        .fold([i32::MAX; 2], |m, r| [m[0].min(r[0][0]), m[1].min(r[1][0])]);
    let [x1, z1] = rects
        .iter()
        .fold([i32::MIN; 2], |m, r| [m[0].max(r[0][1]), m[1].max(r[1][1])]);
    let inside =
        |[x0, z0, x1, z1]: [i32; 4]| (x0..x1).contains(&tile[0]) && (z0..z1).contains(&tile[1]);
    if !inside([x0 - 1, z0 - 1, x1 + 1, z1 + 1]) {
        Listing::Absent
    } else if !inside([x0, z0, x1, z1]) || level < levels[0] || level > levels[1] {
        Listing::Doubtful
    } else {
        Listing::Listed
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

/// The window TS3W tests at a wall point: the first catalog window in the
/// wall tile's object list, which passes the line when its box covers the
/// point at the hit's height. The order of that list is the order objects
/// were added to the lot, which OpenHood does not keep, so every window
/// the tile may list must agree. `Ok(Some(window))` passes the line,
/// `Ok(None)` ends it.
///
/// `is_window` answers for an object with a pose (`true`) or without one;
/// its error is a refusal it has already recorded (`Err(None)`). It is
/// asked only about objects the tile may list.
pub(super) fn tile_window<E>(
    point: Flat,
    y: f32,
    objects: impl IntoIterator<Item = (u64, Placement, Listing)>,
    mut is_window: impl FnMut(u64, bool) -> Result<bool, E>,
) -> Result<Option<u64>, Option<(&'static str, u64)>> {
    let mut listed = Vec::new();
    let mut doubtful = Vec::new();
    for (guid, placement, listing) in objects {
        if listing == Listing::Absent
            || !is_window(guid, placement != Placement::Unplaced).map_err(|_| None)?
        {
            continue;
        }
        let covered = match placement {
            Placement::Box(placed) => covers(placed, point, y),
            Placement::Unbuildable(reason) => return Err(Some((reason, guid))),
            Placement::Unplaced => return Err(Some(("window without pose", guid))),
        };
        match listing {
            Listing::Listed => listed.push((guid, covered)),
            _ => doubtful.push((guid, covered)),
        }
    }
    let passes = |&(_, covered): &(u64, bool)| covered;
    let first_passes = listed.first().is_some_and(passes);
    if listed.iter().any(|w| passes(w) != first_passes) {
        let (guid, _) = listed
            .iter()
            .find(|w| passes(w))
            .copied()
            .unwrap_or(listed[0]);
        return Err(Some(("window in wall", guid)));
    }
    if let Some(&(guid, _)) = doubtful.iter().find(|w| passes(w) != first_passes) {
        return Err(Some(("window tile", guid)));
    }
    Ok(first_passes.then(|| listed[0].0))
}

fn normalised(v: Point) -> (Point, f32) {
    let inverse = 1. / (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (v.map(|c| c * inverse), inverse)
}

/// The eye placed past the wall: from the hit along the line of sight, far
/// enough to clear [`PAST_WALL`] across the wall line. `None` when that
/// point lies beyond the goal; an error when the line runs along the wall.
pub(super) fn eye_past(
    wall: Point,
    eye: Point,
    goal: Point,
    hit: Point,
) -> Result<Option<Point>, &'static str> {
    let (along, _) = normalised(wall);
    let (view, inverse) = normalised(std::array::from_fn(|i| goal[i] - eye[i]));
    let across = [
        view[1] * along[2] - view[2] * along[1],
        view[2] * along[0] - view[0] * along[2],
        view[0] * along[1] - view[1] * along[0],
    ];
    let reach =
        PAST_WALL / (across[0] * across[0] + across[1] * across[1] + across[2] * across[2]).sqrt();
    let travelled = std::array::from_fn::<f32, 3, _>(|i| hit[i] - eye[i]);
    let fraction =
        (travelled[0] * travelled[0] + travelled[1] * travelled[1] + travelled[2] * travelled[2])
            .sqrt()
            * inverse;
    if !(reach.is_finite() && fraction.is_finite()) {
        return Err("window step");
    }
    if fraction + reach * inverse > 1. {
        return Ok(None);
    }
    Ok(Some(std::array::from_fn(|i| hit[i] + reach * view[i])))
}

#[cfg(test)]
mod tests {
    /// The search on level 0 of a graph that holds just `walls` there.
    fn nearest<const N: usize>(
        point: Flat,
        walls: [[Flat; 2]; N],
    ) -> Result<Vec<[Flat; 2]>, &'static str> {
        let graph: Vec<[Vertex; 2]> = walls.iter().map(|ends| ends.map(|end| (end, 0))).collect();
        nearest_walls(point, 0, &graph)
    }

    #[test]
    fn the_search_reads_only_graph_edges_of_its_level() {
        let side = [([17., 3.], 0), ([18., 3.], 0)];
        let point = [17.05, 2.9];
        assert_eq!(
            nearest_walls(point, 0, &[side]),
            Ok(vec![[[18., 3.], [17., 3.]]])
        );
        // A nearer side of the tile in either wall map wins.
        let nearer = [([17., 2.], 0), ([17., 3.], 0)];
        assert_eq!(
            nearest_walls(point, 0, &[side, nearer]),
            Ok(vec![[[17., 3.], [17., 2.]]])
        );
        // Edges of another level, or away from the tile and its corner,
        // take no part.
        let upper = [([17., 2.], 1), ([17., 3.], 1)];
        let away = [([15., 2.], 0), ([15., 3.], 0)];
        assert_eq!(
            nearest_walls(point, 0, &[side, upper, away]),
            Ok(vec![[[18., 3.], [17., 3.]]])
        );
        assert_eq!(
            nearest_walls(point, 1, &[side, upper]),
            Ok(vec![[[17., 3.], [17., 2.]]])
        );
        assert_eq!(nearest_walls(point, 0, &[away]), Ok(vec![]));
        // An edge at the corner that leaves the level still starts there.
        let stair = [([17., 3.], 0), ([17., 2.], 1)];
        assert_eq!(
            nearest_walls(point, 0, &[stair]),
            Ok(vec![[[17., 3.], [17., 2.]]])
        );
    }

    use super::*;

    fn floors(level: i32) -> Option<f32> {
        (0..=3)
            .contains(&level)
            .then_some(level as f32 * 3. - 0.003)
    }

    #[test]
    fn a_point_stands_on_the_highest_floor_below_it_and_above_the_terrain() {
        let level = |y, terrain| point_level([0, 3], y, floors, terrain);
        assert_eq!(level(1.48, Some(0.)), Ok(0));
        // The slack lifts a point just under the next floor onto it.
        assert_eq!(level(2.93, Some(0.)), Ok(1));
        assert_eq!(level(7.2, Some(0.)), Ok(2));
        assert_eq!(level(-2., Some(0.)), Ok(0));
        // Upper levels need the point above the terrain; TS3W skips that
        // test for some lots, so a floor the terrain rejects refuses.
        assert_eq!(level(4.2, Some(0.)), Ok(1));
        assert_eq!(level(3.5, Some(5.)), Err("wall level"));
        assert_eq!(level(3.5, Some(3.2)), Err("wall level"));
        assert_eq!(level(3.5, None), Err("wall level"));
        assert_eq!(
            point_level([0, 1], 3.5, |_| None, None),
            Err("floor height")
        );
    }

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
            Ok(vec![[[17., 3.], [18., 3.]]])
        );
        assert_eq!(
            nearest([17.124, 2.925], walls),
            Ok(vec![[[18., 3.], [17., 3.]]])
        );
        // Two sides of the tile equally near: the order of the hash set
        // decides, so both take part.
        assert_eq!(
            nearest([17.5, 3.5], walls),
            Ok(vec![[[17., 3.], [18., 3.]], [[17., 4.], [17., 3.]]])
        );
        // Only walls around the tile and at its nearest corner count;
        // without one the level below is searched.
        assert_eq!(nearest([14.5, 3.2], walls), Ok(vec![]));
        assert_eq!(nearest([14.5, 3.2], []), Ok(vec![]));
        assert_eq!(
            nearest([15.6, 3.6], walls),
            Ok(vec![[[17., 4.], [16., 4.]]])
        );
        // Halfway between two corners either may be the nearest one.
        assert_eq!(nearest([15.5, 3.5], walls), Err("wall search"));
        // A diagonal counts as a side of its tile.
        assert_eq!(
            nearest([0.45, 0.6], [[[1., 1.], [0., 0.]]]),
            Ok(vec![[[0., 0.], [1., 1.]]])
        );
    }

    #[test]
    fn a_wall_at_the_nearest_corner_takes_part_in_the_search() {
        // The `walk-ag` hit beside a corner: the side of the tile is a
        // little nearer than the wall that only meets its corner, but a
        // hit 0.001 away could reach that wall first.
        let walls = [
            [[16., 4.], [17., 4.]],
            [[15., 4.], [16., 4.]],
            [[17., 3.], [17., 4.]],
            [[18., 3.], [19., 3.]],
            [[17., 3.], [18., 3.]],
        ];
        assert_eq!(
            nearest([17.000_061, 2.937_622], walls),
            Ok(vec![
                [[17., 3.], [17., 4.]],
                [[17., 4.], [17., 3.]],
                [[18., 3.], [17., 3.]],
            ])
        );
        // The scout-e hit at the end of a wall that meets the corner:
        // both walls there are equally near.
        assert_eq!(
            nearest([16.987_61, 3.], walls),
            Ok(vec![
                [[17., 3.], [17., 4.]],
                [[17., 3.], [18., 3.]],
                [[18., 3.], [17., 3.]],
            ])
        );
        // A corner wall farther than the side does not matter.
        let side = [[1., 0.], [1., 1.]];
        let corner = [[1., 1.], [0., 1.]];
        assert_eq!(
            nearest([1.05, 0.6], [side, corner]),
            Ok(vec![[[1., 1.], [1., 0.]]])
        );
        // A nearer one wins, and alone it is the only one.
        assert_eq!(
            nearest([1.05, 0.6], [[[2., 0.], [2., 1.]], [[1., 1.], [0., 2.]]]),
            Ok(vec![[[1., 1.], [0., 2.]]])
        );
        assert_eq!(
            nearest([1.05, 0.6], [corner]),
            Ok(vec![[[1., 1.], [0., 1.]]])
        );
        // On the wall line either order of its ends may be taken.
        assert_eq!(
            nearest([0., 0.3], [[[0., 0.], [0., 1.]]]),
            Ok(vec![[[0., 0.], [0., 1.]], [[0., 1.], [0., 0.]]])
        );
        // A hit beside a tile edge may search a tile without walls.
        assert_eq!(
            nearest([1.000_5, 0.7], [[[0., 0.], [1., 0.]]]),
            Err("wall search")
        );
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
        let eye = eye_past(wall, [0., 1., 1.], [0., 1., -1.], [0., 1., 0.075]).unwrap();
        assert!(close(eye.unwrap(), [0., 1., -0.125]));
        // A slanted line travels farther to clear the same distance.
        let eye = eye_past(wall, [-1., 1., 1.], [1., 1., -1.], [-0.075, 1., 0.075]).unwrap();
        let step = 0.2 / std::f32::consts::FRAC_1_SQRT_2;
        let along = step * std::f32::consts::FRAC_1_SQRT_2;
        assert!(close(eye.unwrap(), [-0.075 + along, 1., 0.075 - along]));
        assert_eq!(
            eye_past(wall, [0., 1., 1.], [0., 1., -0.05], [0., 1., 0.075]),
            Ok(None)
        );
        assert_eq!(
            eye_past(wall, [0., 1., 0.], [3., 1., 0.], [1., 1., 0.]),
            Err("window step")
        );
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
        let over = Placement::Box([[18., 0.8, 2.8], [19.9, 2.6, 3.2]]);
        let beside = Placement::Box([[20., 0.8, 2.8], [21.9, 2.6, 3.2]]);
        let decide =
            |objects: Vec<(u64, Placement, Listing)>| tile_window([18.5, 3.], 1.5, objects, kind);
        use Listing::{Absent, Doubtful, Listed};
        assert_eq!(decide(vec![(1, over, Listed)]), Ok(Some(1)));
        assert_eq!(decide(vec![(1, beside, Listed)]), Ok(None));
        assert_eq!(decide(vec![]), Ok(None));
        // Objects that are no windows or are not listed do not count.
        assert_eq!(decide(vec![(9, over, Listed), (2, over, Absent)]), Ok(None));
        // Every window the tile may list must agree.
        assert_eq!(
            decide(vec![(1, over, Listed), (3, over, Listed)]),
            Ok(Some(1))
        );
        assert_eq!(
            decide(vec![(1, over, Listed), (2, beside, Listed)]),
            Err(Some(("window in wall", 1)))
        );
        assert_eq!(
            decide(vec![(1, over, Listed), (2, beside, Doubtful)]),
            Err(Some(("window tile", 2)))
        );
        assert_eq!(
            decide(vec![(1, over, Doubtful)]),
            Err(Some(("window tile", 1)))
        );
        assert_eq!(decide(vec![(2, beside, Doubtful)]), Ok(None));
        // A listed window without a box, or one without a pose, may
        // decide either way.
        assert_eq!(
            decide(vec![(3, Placement::Unbuildable("window pose"), Doubtful)]),
            Err(Some(("window pose", 3)))
        );
        assert_eq!(
            decide(vec![(4, Placement::Unplaced, Doubtful), (1, over, Listed)]),
            Err(Some(("window without pose", 4)))
        );
        assert_eq!(decide(vec![(9, Placement::Unplaced, Doubtful)]), Ok(None));
        // An unreadable catalog is read only for an object the tile may
        // list.
        assert_eq!(decide(vec![(5, over, Absent)]), Ok(None));
        assert_eq!(decide(vec![(5, beside, Listed)]), Err(None));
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

    #[test]
    fn an_object_is_listed_on_the_tiles_under_its_box_and_its_areas() {
        assert_eq!(tile_span(3.842_723, 4.165_507), Some([3, 5]));
        assert_eq!(tile_span(15.0, 16.0), Some([15, 16]));
        assert_eq!(tile_span(4.0, 4.01), Some([4, 4]));
        // A bound beside a tile edge is in doubt.
        assert_eq!(tile_span(3.975_1, 4.5), None);
        // The `walk-ah` window.
        let model = Some([[3.842_723, 15.127_823], [4.165_507, 16.873_123]]);
        let home = ([4.004, 16.0], 0);
        let list =
            |tile, level, areas: Vec<(Vec<Flat>, i8)>| listing(tile, level, home, model, areas);
        assert_eq!(list([4, 15], 0, vec![]), Listing::Listed);
        assert_eq!(list([3, 16], 0, vec![]), Listing::Listed);
        // A tile beside its tiles may hold it through areas OpenHood does
        // not read.
        assert_eq!(list([5, 15], 0, vec![]), Listing::Doubtful);
        assert_eq!(list([2, 14], 0, vec![]), Listing::Doubtful);
        assert_eq!(list([4, 15], -1, vec![]), Listing::Doubtful);
        assert_eq!(list([6, 15], 0, vec![]), Listing::Absent);
        assert_eq!(list([4, 18], 0, vec![]), Listing::Absent);
        // The catalog may stretch it over the levels above.
        assert_eq!(list([4, 15], 1, vec![]), Listing::Doubtful);
        // Areas add their tiles and levels; one narrower than the inset
        // adds nothing.
        let area = vec![[4.5, 17.5], [5.5, 17.5], [5.5, 18.5]];
        assert_eq!(list([5, 17], 0, vec![(area.clone(), 0)]), Listing::Listed);
        assert_eq!(list([4, 16], 1, vec![(area.clone(), 1)]), Listing::Listed);
        assert_eq!(
            list([6, 18], 0, vec![(vec![[5.0, 17.5], [5.02, 18.5]], 0)]),
            Listing::Absent
        );
        assert_eq!(
            list([5, 17], 0, vec![(vec![[5.5, 16.975_2], [6.5, 18.5]], 0)]),
            Listing::Doubtful
        );
        // The empty box of a model without geometry reaches infinitely far
        // when the object is turned off the axes, and to the largest float
        // when it is not. TS3W's tiles for it are not established.
        for (sin, cos) in [(0., 1.), std::f32::consts::FRAC_PI_4.sin_cos()] {
            let axes = [[cos, 0., -sin], [0., 1., 0.], [sin, 0., cos]];
            let [low, high] = placed_box([[f32::MAX; 3], [f32::MIN; 3]], axes, [4., 0., 16.]);
            let model = Some([[low[0], low[2]], [high[0], high[2]]]);
            for tile in [[4, 16], [90, 3]] {
                assert_eq!(
                    listing(tile, 0, home, model, vec![]),
                    Listing::Doubtful,
                    "{model:?}"
                );
            }
        }
        assert_eq!(tile_span(f32::NAN, 4.5), None);
        // Without a model the object lists the tile it stands on.
        assert_eq!(listing([4, 16], 0, home, None, vec![]), Listing::Listed);
        assert_eq!(listing([2, 16], 0, home, None, vec![]), Listing::Absent);
    }
}
