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
/// Two walls closer to the point than this to each other leave the choice
/// to the original's search order, which is not reproduced.
const TIE: f32 = 1e-5;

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

fn squared_distance(point: Flat, [a, b]: [Flat; 2]) -> f32 {
    let along = [b[0] - a[0], b[1] - a[1]];
    let from_a = [point[0] - a[0], point[1] - a[1]];
    let projected = along[0] * from_a[0] + along[1] * from_a[1];
    let length2 = along[0] * along[0] + along[1] * along[1];
    let [x, z] = if projected <= 0. || length2 == 0. {
        from_a
    } else if projected >= length2 {
        [point[0] - b[0], point[1] - b[1]]
    } else {
        let s = projected / length2;
        [from_a[0] - s * along[0], from_a[1] - s * along[1]]
    };
    x * x + z * z
}

/// Whether the segment is a side or a diagonal of the tile.
fn bounds_tile([a, b]: [Flat; 2], tile: [f32; 2]) -> bool {
    let corner = |p: Flat| {
        (p[0] == tile[0] || p[0] == tile[0] + 1.) && (p[1] == tile[1] || p[1] == tile[1] + 1.)
    };
    corner(a) && corner(b) && a != b
}

/// The wall nearest to a lot-local point among `walls` of its level, with
/// its ends ordered so that the point lies on the side TS3W expects.
/// `Ok(None)` when the level has no walls; an error when the nearest wall
/// is not a side of the point's tile or is tied with another one, since
/// the original searches only the walls around the tile in an order that
/// is not reproduced.
pub(super) fn nearest_wall(
    point: Flat,
    walls: impl IntoIterator<Item = [Flat; 2]>,
) -> Result<Option<[Flat; 2]>, &'static str> {
    let mut best: Option<([Flat; 2], f32)> = None;
    let mut runner_up = f32::INFINITY;
    for wall in walls {
        let distance = squared_distance(point, wall);
        match best {
            Some((_, nearest)) if distance >= nearest => runner_up = runner_up.min(distance),
            _ => {
                if let Some((_, nearest)) = best {
                    runner_up = runner_up.min(nearest);
                }
                best = Some((wall, distance));
            }
        }
    }
    let Some(([a, b], distance)) = best else {
        return Ok(None);
    };
    let tile = [point[0].floor(), point[1].floor()];
    if !bounds_tile([a, b], tile) || runner_up - distance < TIE {
        return Err("wall search");
    }
    let cross = (b[0] - point[0]) * (a[1] - point[1]) - (b[1] - point[1]) * (a[0] - point[0]);
    Ok(Some(if cross > 0. { [b, a] } else { [a, b] }))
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

/// The window TS3W may test at a wall point: a catalog window whose box
/// covers the point at the hit's height. Without one TS3W's test fails
/// whatever the wall's tile lists. `is_window` answers for an object with
/// a pose (`true`) or without one; its error is a refusal it has already
/// recorded (`Err(None)`). A window whose box cannot be built refuses with
/// its reason, and a window without a pose refuses unless a covering
/// window is found first.
pub(super) fn covering_window<E>(
    point: Flat,
    y: f32,
    objects: impl IntoIterator<Item = (u64, Placement)>,
    mut is_window: impl FnMut(u64, bool) -> Result<bool, E>,
) -> Result<Option<u64>, Option<(&'static str, u64)>> {
    let mut window = |guid, placed| is_window(guid, placed).map_err(|_| None);
    let mut unplaced = None;
    for (guid, placement) in objects {
        match placement {
            Placement::Box(placed) => {
                if covers(placed, point, y) && window(guid, true)? {
                    return Ok(Some(guid));
                }
            }
            Placement::Unbuildable(reason) => {
                if window(guid, true)? {
                    return Err(Some((reason, guid)));
                }
            }
            Placement::Unplaced => {
                if window(guid, false)? {
                    unplaced.get_or_insert(guid);
                }
            }
        }
    }
    match unplaced {
        Some(guid) => Err(Some(("window without pose", guid))),
        None => Ok(None),
    }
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
    fn the_nearest_wall_must_border_the_tile_and_faces_the_point() {
        // The walls around the `walk-ad` hit, in lot tiles.
        let walls = [
            [[16., 4.], [17., 4.]],
            [[17., 3.], [17., 4.]],
            [[17., 3.], [18., 3.]],
            [[18., 3.], [19., 3.]],
        ];
        assert_eq!(
            nearest_wall([17.124, 3.075], walls),
            Ok(Some([[17., 3.], [18., 3.]]))
        );
        assert_eq!(
            nearest_wall([17.124, 2.925], walls),
            Ok(Some([[18., 3.], [17., 3.]]))
        );
        // At the corner two walls are equally near.
        assert_eq!(nearest_wall([17.05, 3.05], walls), Err("wall search"));
        // The nearest wall borders another tile.
        assert_eq!(
            nearest_wall([15.5, 3.5], [[[17., 3.], [18., 3.]]]),
            Err("wall search")
        );
        assert_eq!(nearest_wall([15.5, 3.5], []), Ok(None));
        // A diagonal counts as a side of its tile.
        assert_eq!(
            nearest_wall([0.45, 0.6], [[[1., 1.], [0., 0.]]]),
            Ok(Some([[0., 0.], [1., 1.]]))
        );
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
    fn only_a_covering_window_or_an_unknown_one_keeps_the_wall_open() {
        let over = [[18., 0.8, 2.8], [19.9, 2.6, 3.2]];
        let beside = [[20., 0.8, 2.8], [21.9, 2.6, 3.2]];
        let decide =
            |objects: Vec<(u64, Placement)>| covering_window([18.5, 3.], 1.5, objects, kind);
        // A window beside the point and a chair over it leave the wall closed.
        assert_eq!(
            decide(vec![(1, Placement::Box(beside)), (9, Placement::Box(over))]),
            Ok(None)
        );
        assert_eq!(decide(vec![(2, Placement::Box(over))]), Ok(Some(2)));
        // A window whose box cannot be built may cover the point.
        assert_eq!(
            decide(vec![
                (9, Placement::Unbuildable("window bounds")),
                (3, Placement::Unbuildable("window pose"))
            ]),
            Err(Some(("window pose", 3)))
        );
        // A window without a pose may stand anywhere, but a covering one
        // is reported first.
        assert_eq!(
            decide(vec![(4, Placement::Unplaced), (1, Placement::Box(beside))]),
            Err(Some(("window without pose", 4)))
        );
        assert_eq!(
            decide(vec![(4, Placement::Unplaced), (2, Placement::Box(over))]),
            Ok(Some(2))
        );
        assert_eq!(decide(vec![(9, Placement::Unplaced)]), Ok(None));
        // An unreadable catalog over the point refuses through the lookup;
        // away from it the catalog is not read.
        assert_eq!(decide(vec![(5, Placement::Box(beside))]), Ok(None));
        assert_eq!(decide(vec![(5, Placement::Box(over))]), Err(None));
    }
}
