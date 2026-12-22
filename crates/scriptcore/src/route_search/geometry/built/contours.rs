//! Contours of floors, by quarters of a tile, and of walls, edge by edge.

use std::collections::{BTreeMap, BTreeSet};

use super::super::overlap::inside;

/// All four quarters of a tile, those towards -z, +x, +z and -x.
pub(super) const WHOLE: u8 = 15;
/// Distance of a floor from an edge where one falls off it.
pub(super) const LEDGE: f32 = 0.16;
/// Distance of the contours of two tiles from their common edge.
pub(super) const JOINT: f32 = 0.01;
/// Half the thickness of a wall, and half the side of the post at its end.
const HALF_WALL: f32 = 0.075;
const HALF_POST: f32 = 0.15;
/// A corner that is open by more than this many radians has a post.
const OPEN_CORNER: f32 = 3.298_67;

pub(super) type Contour = Vec<[f32; 2]>;

/// A set of quarters for each tile of a lot and of the row around it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Tiles {
    size: [i32; 2],
    cells: Vec<u8>,
}

impl Tiles {
    pub(super) fn new(size: [i32; 2]) -> Self {
        let [width, depth] = size.map(|side| side as usize + 2);
        Self {
            size,
            cells: vec![0; width * depth],
        }
    }

    pub(super) fn of<'a>(size: [i32; 2], contours: impl IntoIterator<Item = &'a Contour>) -> Self {
        let mut tiles = Self::new(size);
        for contour in contours {
            for (at, quarters) in quarters(contour) {
                tiles.set(at, tiles.get(at) | quarters);
            }
        }
        tiles
    }

    fn index(&self, [x, z]: [i32; 2]) -> Option<usize> {
        let [width, depth] = self.size;
        ((-1..=width).contains(&x) && (-1..=depth).contains(&z))
            .then(|| (x + 1) as usize * (depth as usize + 2) + (z + 1) as usize)
    }

    pub(super) fn get(&self, at: [i32; 2]) -> u8 {
        self.index(at).map_or(0, |index| self.cells[index])
    }

    pub(super) fn set(&mut self, at: [i32; 2], quarters: u8) {
        if let Some(index) = self.index(at) {
            self.cells[index] = quarters;
        }
    }

    /// The tiles of the lot itself, along z first.
    pub(super) fn inner(size: [i32; 2]) -> impl Iterator<Item = [i32; 2]> {
        (0..size[0]).flat_map(move |x| (0..size[1]).map(move |z| [x, z]))
    }

    fn all(&self) -> impl Iterator<Item = [i32; 2]> {
        let [width, depth] = self.size;
        (-1..=width).flat_map(move |x| (-1..=depth).map(move |z| [x, z]))
    }

    /// A tile and those that touch it.
    pub(super) fn around([x, z]: [i32; 2]) -> impl Iterator<Item = [i32; 2]> {
        (-1..=1).flat_map(move |dx| (-1..=1).map(move |dz| [x + dx, z + dz]))
    }
}

/// The quarters whose middle a contour holds.
fn quarters(contour: &[[f32; 2]]) -> Vec<([i32; 2], u8)> {
    const MIDDLE: [[f32; 2]; 4] = [[0.5, 0.2], [0.8, 0.5], [0.5, 0.8], [0.2, 0.5]];
    let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for &[x, z] in contour {
        bounds = [
            bounds[0].min(x),
            bounds[1].min(z),
            bounds[2].max(x),
            bounds[3].max(z),
        ];
    }
    let [left, bottom, right, top] = bounds;
    let mut found = Vec::new();
    for x in left.floor() as i32..right.ceil() as i32 {
        for z in bottom.floor() as i32..top.ceil() as i32 {
            let bits = (0..4)
                .filter(|&k| {
                    let [dx, dz] = MIDDLE[k];
                    inside(contour, x as f32 + dx, z as f32 + dz)
                })
                .fold(0, |bits, k| bits | 1 << k);
            if bits != 0 {
                found.push(([x, z], bits));
            }
        }
    }
    found
}

/// The neighbour across the outer edge of a quarter, and its quarter there.
fn across([x, z]: [i32; 2], quarter: usize) -> ([i32; 2], u8) {
    match quarter {
        0 => ([x, z - 1], 4),
        1 => ([x + 1, z], 8),
        2 => ([x, z + 1], 1),
        _ => ([x - 1, z], 2),
    }
}

/// Whole tiles that follow each other along z.
struct Strip {
    x: i32,
    first: i32,
    last: i32,
    /// Distances from the edges towards -z, +x, +z and -x.
    gaps: [f32; 4],
}

impl Strip {
    fn contour(self) -> Contour {
        let [before, right, after, left] = self.gaps;
        let [x0, x1] = [self.x as f32 + left, self.x as f32 + 1. - right];
        let [z0, z1] = [self.first as f32 + before, self.last as f32 + 1. - after];
        vec![[x0, z1], [x0, z0], [x1, z0], [x1, z1]]
    }

    /// Takes the next tile in, when nothing but its place is different.
    fn extend(&mut self, [x, z]: [i32; 2], gaps: [f32; 4]) -> bool {
        let joins = [self.x, self.last + 1] == [x, z]
            && [self.gaps[2], gaps[0]] == [JOINT; 2]
            && [self.gaps[1], self.gaps[3]] == [gaps[1], gaps[3]];
        if joins {
            self.last = z;
            self.gaps[2] = gaps[2];
        }
        joins
    }
}

/// Contours for the chosen tiles: strips of whole tiles, and triangles for
/// the others. `ledge` is the distance from an edge without a neighbour.
fn contours(tiles: &Tiles, chosen: &BTreeSet<[i32; 2]>, ledge: f32) -> Vec<Contour> {
    let mut found = Vec::new();
    let mut strips: Vec<Strip> = Vec::new();
    for &at in chosen {
        let own = tiles.get(at);
        let gaps = [0, 1, 2, 3].map(|quarter| {
            let (neighbour, other) = across(at, quarter);
            if tiles.get(neighbour) & other == 0 {
                ledge
            } else {
                JOINT
            }
        });
        if own != WHOLE {
            let present = (0..4).filter(|quarter| own & 1 << quarter != 0);
            found.extend(present.map(|quarter| triangle(at, own, quarter, gaps[quarter], ledge)));
        } else if !strips
            .last_mut()
            .is_some_and(|strip| strip.extend(at, gaps))
        {
            let [x, z] = at;
            strips.push(Strip {
                x,
                first: z,
                last: z,
                gaps,
            });
        }
    }
    found.extend(strips.into_iter().map(Strip::contour));
    found
}

/// One quarter of a tile. Two that lie side by side meet at their edge.
fn triangle([x, z]: [i32; 2], own: u8, quarter: usize, outer: f32, ledge: f32) -> Contour {
    let side = |by: usize| {
        if own & 1 << ((quarter + by) % 4) == 0 {
            ledge * std::f32::consts::SQRT_2
        } else {
            0.
        }
    };
    // In a frame where the outer edge runs from (-0.5, -0.5) to (0.5, -0.5)
    // and the tip is the middle of the tile. The next quarter lies at +u.
    let [after, before] = [side(1), side(3)];
    let base = outer - 0.5;
    let corners = [
        [base + before, base],
        [-base - after, base],
        [(before - after) * 0.5, -(before + after) * 0.5],
    ];
    let place = |[u, v]: [f32; 2]| {
        let [dx, dz] = match quarter {
            0 => [u, v],
            1 => [-v, u],
            2 => [-u, -v],
            _ => [v, -u],
        };
        [x as f32 + 0.5 + dx, z as f32 + 0.5 + dz]
    };
    corners.map(place).to_vec()
}

/// The saved contours away from the changed tiles and new ones for the rest,
/// when any tile is not as it was.
pub(super) fn patched(
    saved: &[Contour],
    old: &Tiles,
    new: &Tiles,
    ledge: f32,
) -> Option<Vec<Contour>> {
    let near: BTreeSet<[i32; 2]> = new
        .all()
        .filter(|&at| old.get(at) != new.get(at))
        .flat_map(Tiles::around)
        .collect();
    if near.is_empty() {
        return None;
    }
    let mut chosen = near.clone();
    let mut kept = Vec::new();
    for contour in saved {
        let tiles = quarters(contour);
        if tiles.iter().any(|(at, _)| near.contains(at)) {
            chosen.extend(tiles.iter().map(|&(at, _)| at));
        } else {
            kept.push(contour.clone());
        }
    }
    chosen.retain(|&at| new.get(at) != 0);
    kept.extend(contours(new, &chosen, ledge));
    Some(kept)
}

/// What is left of these contours on a floor, when not all of it is.
pub(super) fn cut<'a>(
    saved: impl IntoIterator<Item = &'a Contour>,
    floor: &Tiles,
) -> Option<Vec<Contour>> {
    let old = Tiles::of(floor.size, saved);
    let mut new = old.clone();
    for (cell, floor) in new.cells.iter_mut().zip(&floor.cells) {
        *cell &= floor;
    }
    let chosen = new.all().filter(|&at| new.get(at) != 0).collect();
    (new != old).then(|| contours(&new, &chosen, 0.))
}

/// Both ends of a wall in quarters of a tile, the smaller one first.
pub(super) type Ends = [[i32; 2]; 2];

fn quartered(point: [f32; 2]) -> [i32; 2] {
    point.map(|n| (n * 4.).round() as i32)
}

pub(super) fn ends(a: [f32; 2], b: [f32; 2]) -> Ends {
    let [a, b] = [a, b].map(quartered);
    [a.min(b), a.max(b)]
}

/// What a contour of a wall shape stands for.
#[derive(Debug, PartialEq)]
enum Piece {
    Edge(Ends),
    Post([i32; 2]),
}

fn piece(contour: &[[f32; 2]]) -> Option<Piece> {
    let &[a, b, c, d] = contour else {
        return None;
    };
    let is = |a: [f32; 2], b: [f32; 2], half: f32| {
        ((b[0] - a[0]).hypot(b[1] - a[1]) - 2. * half).abs() < 0.01
    };
    let middle = |a: [f32; 2], b: [f32; 2]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
    if is(a, b, HALF_POST) && is(b, c, HALF_POST) {
        Some(Piece::Post(quartered(middle(a, c))))
    } else if is(b, c, HALF_WALL) && is(d, a, HALF_WALL) {
        Some(Piece::Edge(ends(middle(b, c), middle(d, a))))
    } else if is(a, b, HALF_WALL) && is(c, d, HALF_WALL) {
        Some(Piece::Edge(ends(middle(a, b), middle(c, d))))
    } else {
        None
    }
}

fn rectangle(ends: Ends) -> Contour {
    let [[ax, az], [bx, bz]] = ends.map(|end| end.map(|n| n as f32 * 0.25));
    let by = HALF_WALL / (bx - ax).hypot(bz - az);
    let [nx, nz] = [(az - bz) * by, (bx - ax) * by];
    vec![
        [ax + nx, az + nz],
        [bx + nx, bz + nz],
        [bx - nx, bz - nz],
        [ax - nx, az - nz],
    ]
}

fn post(at: [i32; 2]) -> Contour {
    let [x, z] = at.map(|n| n as f32 * 0.25);
    let r = HALF_POST;
    vec![
        [x - r, z - r],
        [x + r, z - r],
        [x + r, z + r],
        [x - r, z + r],
    ]
}

/// Whether walls that leave a point in these directions end there or turn.
fn has_post(mut directions: Vec<f32>) -> bool {
    directions.sort_unstable_by(f32::total_cmp);
    let round = directions
        .first()
        .map(|first| first + std::f32::consts::TAU);
    let next = directions.iter().skip(1).copied().chain(round);
    directions
        .iter()
        .zip(next)
        .any(|(from, to)| to - from > OPEN_CORNER)
}

/// The solid and the open contours of a level's walls, when they change.
/// A wall with `None` has a product that cannot be read: it lets Sims through
/// if it did when the lot was saved.
pub(super) fn walls(
    saved: [&[Contour]; 2],
    now: &BTreeMap<Ends, Option<bool>>,
) -> Option<[Vec<Contour>; 2]> {
    let mut before = BTreeMap::new();
    for (open, contours) in [false, true].into_iter().zip(saved) {
        for contour in contours {
            if let Some(Piece::Edge(ends)) = piece(contour) {
                before.insert(ends, open);
            }
        }
    }
    let settle = |(ends, open): (&Ends, &Option<bool>)| {
        let open = open.or_else(|| before.get(ends).copied());
        (*ends, open.unwrap_or(false))
    };
    let now: BTreeMap<Ends, bool> = now.iter().map(settle).collect();
    let changed: BTreeSet<Ends> = before
        .keys()
        .chain(now.keys())
        .filter(|ends| before.get(*ends) != now.get(*ends))
        .copied()
        .collect();
    if changed.is_empty() {
        return None;
    }
    let points: BTreeSet<[i32; 2]> = changed.iter().flatten().copied().collect();
    let mut result = saved.map(|contours| {
        let stays = |contour: &&Contour| match piece(contour) {
            Some(Piece::Edge(ends)) => !changed.contains(&ends),
            Some(Piece::Post(at)) => !points.contains(&at),
            None => true,
        };
        contours.iter().filter(stays).cloned().collect::<Vec<_>>()
    });
    for ends in &changed {
        if let Some(&open) = now.get(ends) {
            result[usize::from(open)].push(rectangle(*ends));
        }
    }
    let mut meeting = BTreeMap::<[i32; 2], (Vec<f32>, bool)>::new();
    for (&[a, b], &open) in &now {
        for (from, to) in [(a, b), (b, a)] {
            if points.contains(&from) {
                let [dx, dz] = [to[0] - from[0], to[1] - from[1]].map(|n| n as f32);
                let (directions, solid) = meeting.entry(from).or_default();
                directions.push(dz.atan2(dx));
                *solid |= !open;
            }
        }
    }
    for (at, (directions, solid)) in meeting {
        if solid && has_post(directions) {
            result[0].push(post(at));
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [i32; 2] = [6, 6];

    fn tiles(set: impl IntoIterator<Item = ([i32; 2], u8)>) -> Tiles {
        let mut tiles = Tiles::new(SIZE);
        for (at, quarters) in set {
            tiles.set(at, quarters);
        }
        tiles
    }

    fn area(contour: &[[f32; 2]]) -> f32 {
        let next = contour.iter().cycle().skip(1);
        let doubled = contour.iter().zip(next);
        let doubled = doubled.map(|(a, b)| a[0] * b[1] - a[1] * b[0]);
        doubled.sum::<f32>().abs() * 0.5
    }

    #[test]
    fn contours_hold_exactly_the_quarters_they_are_made_for() {
        for own in 0..=WHOLE {
            for ledge in [0., JOINT, LEDGE] {
                let new = tiles([([2, 3], own), ([2, 4], WHOLE), ([3, 3], 5)]);
                let made = patched(&[], &tiles([]), &new, ledge).unwrap();
                assert_eq!(Tiles::of(SIZE, &made), new, "{own} {ledge}");
            }
        }
    }

    #[test]
    fn a_strip_keeps_off_the_edges_that_one_falls_from() {
        let new = tiles((1..4).map(|z| ([2, z], WHOLE)));
        let made = patched(&[], &tiles([]), &new, LEDGE).unwrap();
        let [strip] = &made[..] else {
            panic!("{made:?}");
        };
        let expected = [[2.16, 3.84], [2.16, 1.16], [2.84, 1.16], [2.84, 3.84]];
        for (point, expected) in strip.iter().zip(expected) {
            for axis in 0..2 {
                assert!((point[axis] - expected[axis]).abs() < 1e-5, "{strip:?}");
            }
        }
        // Half a tile is cut along its diagonal at the same distance.
        let half = patched(&[], &tiles([]), &tiles([([2, 3], 3)]), LEDGE).unwrap();
        let whole: f32 = half.iter().map(|contour| area(contour)).sum();
        let leg = 1. - LEDGE * (2. + std::f32::consts::SQRT_2);
        assert!((whole - leg * leg * 0.5).abs() < 1e-4, "{half:?}");
    }

    #[test]
    fn contours_away_from_a_change_stay_as_they_were_saved() {
        let far: Contour = vec![[0.02, 0.98], [0.02, 0.02], [0.98, 0.02], [0.98, 0.98]];
        let old = Tiles::of(SIZE, [&far]);
        assert_eq!(patched(std::slice::from_ref(&far), &old, &old, LEDGE), None);
        let mut new = old.clone();
        new.set([4, 4], WHOLE);
        let made = patched(std::slice::from_ref(&far), &old, &new, LEDGE).unwrap();
        assert_eq!(made.len(), 2);
        assert_eq!(made[0], far);
    }

    #[test]
    fn a_wall_is_known_again_by_its_contour() {
        for (a, b) in [
            ([1., 2.], [2., 2.]),
            ([1., 2.], [1., 3.]),
            ([1., 2.], [2., 3.]),
            ([1., 3.], [2., 2.]),
        ] {
            let ends = ends(b, a);
            assert_eq!(piece(&rectangle(ends)), Some(Piece::Edge(ends)));
        }
        assert_eq!(piece(&post([4, 8])), Some(Piece::Post([4, 8])));
    }

    #[test]
    fn posts_stand_where_walls_end_or_turn() {
        let line = |points: &[[f32; 2]]| -> BTreeMap<Ends, Option<bool>> {
            let pairs = points.windows(2);
            pairs.map(|p| (ends(p[0], p[1]), Some(false))).collect()
        };
        let posts = |made: &[Vec<Contour>; 2]| -> Vec<[i32; 2]> {
            let pieces = made[0].iter().filter_map(|contour| piece(contour));
            let posts = pieces.filter_map(|piece| match piece {
                Piece::Post(at) => Some(at),
                Piece::Edge(_) => None,
            });
            posts.collect()
        };
        let straight = line(&[[1., 1.], [2., 1.], [3., 1.]]);
        let first = walls([&[], &[]], &straight).unwrap();
        assert_eq!(posts(&first), [[4, 4], [12, 4]]);
        assert_eq!(walls([&first[0], &first[1]], &straight), None);
        // The end becomes a corner, and the corner is an end again.
        let turned = line(&[[1., 1.], [2., 1.], [3., 1.], [3., 2.]]);
        let second = walls([&first[0], &first[1]], &turned).unwrap();
        assert_eq!(second[0].len(), 3 + 3);
        let back = walls([&second[0], &second[1]], &straight).unwrap();
        assert_eq!(posts(&back), [[4, 4], [12, 4]]);
        assert_eq!(back[0].len(), 2 + 2);
        // A wall that opens leaves the solid shape and needs no post.
        let open = straight.keys().map(|ends| (*ends, Some(true))).collect();
        let opened = walls([&first[0], &first[1]], &open).unwrap();
        assert_eq!([opened[0].len(), opened[1].len()], [0, 2]);
        // One that cannot be read stays what it was.
        let unread = straight.keys().map(|ends| (*ends, None)).collect();
        assert_eq!(walls([&opened[0], &opened[1]], &unread), None);
    }
}
