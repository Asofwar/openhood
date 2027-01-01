//! What the walls around an object must be for it, and where it puts one
//! that goes on a wall. See docs/scriptcore/WorldPlacement.md.

use super::{
    product::Product,
    wall_kinds::{Fit, Standing},
    wall_sides::{around, opened, WallSides},
};
use crate::{
    footprints::FootprintState,
    route_plan::Unsupported,
    route_search::{
        planner::world_grid::bounds,
        world::SavedSearchWorld,
        world_candidate::{Crossing, EdgeProduct},
    },
    saved_native_reader::Reader,
};
use oh_dbpf::Tgi;
use oh_formats::{
    catalog_wall,
    objd::{self, DirectedWallCutout},
    types,
};
use oh_world::native_objects::NativeLocation;

/// Wall words that tie an object to a wall.
const AT_WALL: u32 = 0x403f;
/// A wall is this near to the side that needs it.
const REACH: f32 = 0.2;
const EIGHTH: f32 = std::f32::consts::FRAC_PI_4;

/// An object that has to do with walls.
pub(in crate::saved_native_reader) struct WallObject {
    id: u64,
    word: u32,
    cuts: Vec<DirectedWallCutout>,
    /// Width of the opening in tiles.
    width: u32,
    /// Low X, low Z, high X and high Z of the areas on its own level.
    bounds: Option<[f32; 4]>,
    /// It can stand on the ground too.
    either: bool,
    /// Another product stands for it on a diagonal wall.
    twin: bool,
    /// Its model takes two tiles of a diagonal.
    wide: bool,
    /// It stands in the middle of a tile, not on the grid of half tiles.
    whole: bool,
    /// A diagonal moves it before it takes its tile.
    shifts: bool,
}

/// What the walls say to a tested pose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Walls {
    Fit,
    /// The text says why.
    Refuse(&'static str),
    /// Nothing refuses, but this rule or product is not known.
    Unknown(&'static str),
}

/// The steps from a corner of the tile grid to the eight around it.
const AROUND: [[i32; 2]; 8] = [
    [-1, -1],
    [-1, 0],
    [-1, 1],
    [0, -1],
    [0, 1],
    [1, -1],
    [1, 0],
    [1, 1],
];

impl WallObject {
    /// `None` for an object that no wall concerns.
    pub(in crate::saved_native_reader) fn read(
        reader: &Reader,
        areas: Option<&FootprintState>,
        id: u64,
    ) -> Result<Option<Self>, Unsupported> {
        let points: Vec<[f32; 2]> = areas
            .into_iter()
            .flat_map(|areas| areas.placement_outlines(0, 5))
            .flat_map(|(points, ..)| points.iter().copied())
            .collect();
        Self::within(reader, bounds(&points), id)
    }

    /// The same for known `bounds` of the areas on its own level.
    pub(super) fn within(
        reader: &Reader,
        bounds: Option<[f32; 4]>,
        id: u64,
    ) -> Result<Option<Self>, Unsupported> {
        let object = reader.world.handle_for_guid(id);
        let object = object.and_then(|handle| reader.world.get(handle));
        let key = object.ok_or(Unsupported)?.catalog;
        let Some(key) = key.filter(|key| key.type_id == oh_formats::types::OBJD) else {
            return Ok(None);
        };
        let data = crate::object_factory::saved_or_catalog(key);
        let product = data.and_then(|data| {
            let read = data.map(|data| objd::catalog_entry(&data));
            Ok(read.transpose()?)
        });
        let product = match product {
            Ok(Some(product)) => product,
            Ok(None) => return Ok(None),
            Err(_) => {
                unknown(id, "product", 0, [0.; 2]);
                return Ok(None);
            }
        };
        let word = product.wall_placement;
        if word & (AT_WALL | 0xfc0) == 0 && product.wall_cutouts.is_empty() {
            return Ok(None);
        }
        let whole_tiles = product.object_flags & 1 << 9 != 0;
        let wide = match product.wall_cutouts.len() {
            0 => word & 0x1_0000 != 0 && reader.route_model_width(id)?.ceil() == 2.,
            rows => rows & !1 == 4,
        };
        Ok(Some(Self {
            id,
            word,
            width: product.passage_width,
            bounds,
            either: word & 1 << 14 != 0 && product.object_flags & 1 << 24 != 0,
            twin: product.diagonal_product.is_some(),
            wide,
            whole: whole_tiles || !product.wall_cutouts.is_empty(),
            shifts: product.object_flags & 0x100 == 0
                && (word & 0x400f != 0 || !product.wall_cutouts.is_empty()),
            cuts: product.wall_cutouts,
        }))
    }

    /// Whether it goes on a wall.
    pub(in crate::saved_native_reader) fn hangs(&self) -> bool {
        self.word & AT_WALL != 0
    }

    /// Whether it opens the wall that it is in.
    #[cfg(test)]
    pub(in crate::saved_native_reader) fn opens(&self) -> bool {
        !self.cuts.is_empty()
    }

    /// Whether it can stand on the ground too.
    pub(in crate::saved_native_reader) fn either(&self) -> bool {
        self.either
    }

    /// The edges that a pose asks about. `None` when they are not known.
    fn sides(&self, at: [f32; 2], octant: i32, pivot: [f32; 2]) -> Option<WallSides> {
        if !self.cuts.is_empty() {
            return opened(self.word, &self.cuts, self.width, at, octant);
        }
        Some(around(self.word, self.bounds?, pivot, octant))
    }

    /// Why the walls refuse a pose. `at` is the object's Location on the lot,
    /// `angle` is its turn there.
    pub(in crate::saved_native_reader) fn refusal(
        &self,
        world: &SavedSearchWorld<'_>,
        lot: u64,
        level: i32,
        at: [f32; 2],
        angle: f32,
    ) -> Result<Option<&'static str>, Unsupported> {
        // The other state of such an object needs no wall.
        if self.either {
            return Ok(None);
        }
        self.unmet(world, lot, level, at, angle)
    }

    /// The same for an object that has to be on a wall.
    pub(in crate::saved_native_reader) fn unmet(
        &self,
        world: &SavedSearchWorld<'_>,
        lot: u64,
        level: i32,
        at: [f32; 2],
        angle: f32,
    ) -> Result<Option<&'static str>, Unsupported> {
        let octant = octant(angle);
        let flat = octant as f32 * EIGHTH;
        let pivot = world.hypothetical_outline(self.id, &[[0.; 2]], at, flat, 0)?[0];
        let Some(sides) = self.sides(at, octant, pivot) else {
            self.unknown("sides", level, at);
            return Ok(None);
        };
        for side in &sides.needed {
            let fit = match world.edge_product(lot, side.edge, level)? {
                EdgeProduct::Bare => return Ok(Some("no wall holds the object there")),
                EdgeProduct::Known(key, data) => {
                    Standing::read(key, &data).map_or(Fit::Fails, |wall| wall.fits(self.word))
                }
                EdgeProduct::Unread => Fit::Unknown("wall_product"),
            };
            match fit {
                Fit::Holds if side.distance <= REACH => {}
                Fit::Holds => return Ok(Some("the wall is out of the object's reach")),
                Fit::Fails => return Ok(Some("the wall there holds no such object")),
                Fit::IfWholeStorey => self.unknown("wall_of_gable", level, at),
                Fit::Unknown(name) => self.unknown(name, level, at),
            }
        }
        for &edge in &sides.free {
            match world.edge_wall(lot, edge, level)? {
                Crossing::Clear => {}
                Crossing::Blocked(..) => return Ok(Some("a wall is in the way")),
                Crossing::Unread(_) => self.unknown("free_side", level, at),
            }
        }
        Ok(None)
    }

    /// The edges that hold the object at a pose. None without areas on its
    /// own level: the original asks no wall for such an object.
    pub(super) fn held_by(
        &self,
        world: &SavedSearchWorld<'_>,
        at: [f32; 2],
        octant: i32,
    ) -> Result<Option<WallSides>, Unsupported> {
        if self.cuts.is_empty() && self.bounds.is_none() {
            return Ok(Some(WallSides::default()));
        }
        let turn = octant as f32 * EIGHTH;
        let pivot = world.hypothetical_outline(self.id, &[[0.; 2]], at, turn, 0)?[0];
        Ok(self.sides(at, octant, pivot))
    }

    /// The whole answer of the walls to a tested pose. A known refusal comes
    /// before a rule that is not known.
    pub(super) fn tested(
        &self,
        world: &SavedSearchWorld<'_>,
        lot: u64,
        level: i32,
        at: [f32; 2],
        angle: f32,
        product: &Product,
    ) -> Result<Walls, Unsupported> {
        let Some(sides) = self.held_by(world, at, octant(angle))? else {
            return Ok(Walls::Unknown("wall_sides"));
        };
        let mut open = None;
        for side in &sides.needed {
            let [from, to] = side.edge;
            if from[0] != to[0] && from[1] != to[1] && product.needs_twin() {
                return Ok(Walls::Refuse("a diagonal wall takes another product"));
            }
            if side.distance > REACH {
                return Ok(Walls::Refuse("the wall is out of the object's reach"));
            }
            let (key, wall) = match world.edge_product(lot, side.edge, level)? {
                EdgeProduct::Bare => return Ok(Walls::Refuse("no wall holds the object there")),
                EdgeProduct::Unread => {
                    open = open.or(Some("wall_product"));
                    continue;
                }
                EdgeProduct::Known(key, data) => (key, Standing::read(key, &data)),
            };
            let taken = wall.is_some_and(|wall| self.closed_to_openings(key, wall, level, product));
            match wall.map_or(Fit::Fails, |wall| wall.fits(self.word)) {
                Fit::Fails => {
                    return Ok(Walls::Refuse("the wall there holds no such object"));
                }
                _ if taken => return Ok(Walls::Refuse("the wall there takes no opening")),
                Fit::Holds => {}
                Fit::IfWholeStorey => open = open.or(Some("wall_of_gable")),
                Fit::Unknown(name) => open = open.or(Some(name)),
            }
        }
        for &edge in &sides.free {
            match world.edge_wall(lot, edge, level)? {
                Crossing::Clear => {}
                Crossing::Blocked(..) => return Ok(Walls::Refuse("a wall is in the way")),
                Crossing::Unread(_) => open = open.or(Some("free_side")),
            }
        }
        if product.opening() {
            for tile in sides.needed.iter().skip(1) {
                match joint(world, lot, level, tile.edge)? {
                    Walls::Fit => {}
                    Walls::Unknown(name) => open = open.or(Some(name)),
                    refusal => return Ok(refusal),
                }
            }
        }
        Ok(open.map_or(Walls::Fit, Walls::Unknown))
    }

    /// Whether this wall takes no openings of the product.
    fn closed_to_openings(&self, key: Tgi, wall: Standing, level: i32, product: &Product) -> bool {
        /// Wall kind that no product of several storeys opens.
        const ONE_STOREY: u32 = 10;
        if self.cuts.is_empty() {
            return false;
        }
        let kind = |wanted| matches!(wall, Standing::Wall { kind, .. } if kind == wanted);
        let wall = |instance| key.type_id == catalog_wall::TYPE && key.instance == instance;
        (wall(catalog_wall::POOL) && !product.window())
            || wall(catalog_wall::FOUNTAIN)
            || (level < 0 && wall(catalog_wall::BASEMENT))
            || (product.levels > 1 && kind(ONE_STOREY))
    }

    fn unknown(&self, rule: &str, level: i32, at: [f32; 2]) {
        unknown(self.id, rule, level, at);
    }

    /// The Location of an object whose origin is at `origin` on the lot: half
    /// tiles, and on a diagonal the tile in front of the wall.
    pub(in crate::saved_native_reader) fn located(
        &self,
        origin: [f32; 2],
        octant: i32,
    ) -> [f32; 2] {
        let shifts = octant & 1 != 0 && self.shifts;
        if !self.hangs() && !shifts {
            return origin;
        }
        let [x, z] = origin.map(halved);
        let [dx, dz] = if shifts {
            DIAGONAL[usize::from(self.wide)][octant as usize / 2]
        } else {
            [0.; 2]
        };
        [x + dx, z + dz]
    }

    /// Where the origin of the object is at a Location that the hand chose.
    pub(in crate::saved_native_reader) fn origin(
        &self,
        world: &SavedSearchWorld<'_>,
        at: [f32; 2],
        octant: i32,
    ) -> Result<[f32; 2], Unsupported> {
        let angle = octant as f32 * EIGHTH;
        Ok(world.hypothetical_outline(self.id, &[[0.; 2]], at, angle, 0)?[0])
    }

    /// The Location that the hand gives an object whose origin would be at
    /// `origin`. What takes whole tiles goes to the middle of one.
    fn on_grid(&self, origin: [f32; 2], octant: i32) -> [f32; 2] {
        let at = self.located(origin, octant);
        if self.whole {
            at.map(|v| v.floor() + 0.5)
        } else {
            at
        }
    }

    /// The Locations to try for an object whose middle the pointer is on, the
    /// best first: the turn that it has, then the nearest ones. `middle` is
    /// the middle of the model, X and Z. The first place is also where the
    /// object stays when no wall takes it.
    pub(in crate::saved_native_reader) fn tries(
        &self,
        point: [f32; 2],
        [x, z]: [f32; 2],
        octant: i32,
    ) -> Vec<([f32; 2], i32)> {
        let turns: &[i32] = if self.twin {
            &[0, 2, 4, 6]
        } else {
            &[0, 1, 7, 2, 6, 3, 5, 4]
        };
        let place = |octant: i32| {
            let (sin, cos) = (octant as f32 * EIGHTH).sin_cos();
            let from = [point[0] - x * cos - z * sin, point[1] + x * sin - z * cos];
            self.on_grid(from, octant)
        };
        let mut tries: Vec<_> = turns
            .iter()
            .map(|turn| (octant + turn).rem_euclid(8))
            .map(|octant| (place(octant), octant))
            .collect();
        if !self.twin && !self.cuts.is_empty() && octant & 1 == 0 {
            let [x, z] = tries[0].0;
            let beside = [[-1., 0.], [0., -1.], [1., 0.], [0., 1.]];
            tries.extend(beside.map(|[dx, dz]| ([x + dx, z + dz], octant)));
        }
        tries
    }
}

/// Whether a wall runs into an opening of several tiles where the tile with
/// this edge starts. A corner with no more than two edges is a plain one.
fn joint(
    world: &SavedSearchWorld<'_>,
    lot: u64,
    level: i32,
    [node, end]: [[i32; 2]; 2],
) -> Result<Walls, Unsupported> {
    let along = [end[0] - node[0], end[1] - node[1]];
    let (mut edges, mut found) = (0, Walls::Fit);
    for step in AROUND {
        let far = [node[0] + step[0], node[1] + step[1]];
        let wall = match world.edge_product(lot, [node, far], level)? {
            EdgeProduct::Bare => continue,
            EdgeProduct::Known(key, data) => Standing::read(key, &data),
            EdgeProduct::Unread => None,
        };
        edges += 1;
        if step[0] * along[1] == step[1] * along[0] || matches!(found, Walls::Refuse(_)) {
            continue;
        }
        found = match wall {
            Some(Standing::Wall { fence: false, .. }) => {
                Walls::Refuse("a wall runs into the opening")
            }
            // A fence does so when it is higher than the model.
            Some(_) => Walls::Unknown("joint_fence"),
            None => Walls::Unknown("joint_wall"),
        };
    }
    Ok(if edges > 2 { found } else { Walls::Fit })
}

/// Added to the half tiles for the four diagonal turns, for an object of one
/// tile and for one of two.
const DIAGONAL: [[[f32; 2]; 4]; 2] = [
    [[-0.5, -0.5], [-0.5, 0.5], [0.5, 0.5], [0.5, -0.5]],
    [[-0.5, 0.], [0., 0.5], [0.5, 0.], [0., -0.5]],
];

/// The point that gives an object its storey: the one on the floor under an
/// object that is moved up or down its wall, and otherwise its own point. A Sim
/// or a chair can still have the height that it had at an earlier place.
pub(in crate::saved_native_reader) fn foot(
    reader: &Reader,
    id: u64,
    [x, y, z]: [f32; 3],
) -> [f32; 3] {
    let raised = reader.components.get(&id).map_or(0., |c| c.elevation);
    let hangs = || matches!(WallObject::read(reader, None, id), Ok(Some(own)) if own.hangs());
    if raised == 0. || !hangs() {
        return [x, y, z];
    }
    [x, y - raised, z]
}

/// Nothing is refused for a rule or a product that is not known.
fn unknown(id: u64, rule: &str, level: i32, at: [f32; 2]) {
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        eprintln!("HAND_WALL_UNKNOWN rule={rule} object={id:016X} level={level} at={at:?}");
    }
}

/// Gives an object that goes on a wall the Location that it has at this point
/// of the world. On a diagonal wall it is not the point where the object stands.
pub(in crate::saved_native_reader) fn locate(
    reader: &Reader,
    id: u64,
    lot: u64,
    position: [f32; 3],
    location: &mut NativeLocation,
) {
    let object = reader.world.handle_for_guid(id);
    let object = object.and_then(|handle| reader.world.get(handle));
    let goods = object
        .is_some_and(|o| !o.spatial.sim && o.catalog.is_some_and(|key| key.type_id == types::OBJD));
    if !goods || ![location.x, location.z].into_iter().all(f32::is_finite) {
        return;
    }
    let Ok(Some(own)) = WallObject::read(reader, None, id) else {
        return;
    };
    let lots = reader.routing.as_ref().map(|routing| &routing.lots);
    let frame = lots.and_then(|lots| lots.iter().find(|frame| frame.id() == lot));
    let (Some(frame), Some(pose)) = (frame, reader.world.world_pose(id)) else {
        return;
    };
    let front = frame.world_to_local(pose.transform_point([0., 0., 1.]));
    let middle = frame.world_to_local(pose.position);
    let angle = (front[0] - middle[0]).atan2(front[2] - middle[2]);
    let [x, _, z] = frame.world_to_local(position);
    [location.x, location.z] = own.located([x, z], octant(angle));
}

fn halved(value: f32) -> f32 {
    (value * 2.).round_ties_even() * 0.5
}

pub(in crate::saved_native_reader) fn octant(angle: f32) -> i32 {
    ((angle / EIGHTH).round_ties_even() as i32).rem_euclid(8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn door(rows: usize, twin: bool) -> WallObject {
        let row = DirectedWallCutout {
            start: [-0.5, 0.],
            end: [0.5, 0.],
            storey: 0,
            mask_key_index: 0,
            mask: None,
        };
        WallObject {
            id: 1,
            word: 2,
            cuts: vec![row; rows],
            width: 1,
            bounds: None,
            either: false,
            twin,
            wide: rows & !1 == 4,
            whole: true,
            shifts: true,
        }
    }

    /// Turns a point of the model with the object.
    fn turned([x, z]: [f32; 2], octant: i32) -> [f32; 2] {
        let (sin, cos) = (octant as f32 * EIGHTH).sin_cos();
        [x * cos + z * sin, z * cos - x * sin]
    }

    #[test]
    fn a_door_keeps_its_turn_while_it_can_and_takes_the_nearest_one_then() {
        // The pointer is on a wall along X, the door has it behind itself.
        let tries = door(2, false).tries([2.6, 3.1], [0., -0.5], 4);
        let turns: Vec<i32> = tries.iter().map(|t| t.1).collect();
        assert_eq!(turns, [4, 5, 3, 6, 2, 7, 1, 0, 4, 4, 4, 4]);
        assert_eq!(tries[0].0, [2.5, 2.5]);
        // The last ones are the tiles beside the first.
        let beside: Vec<_> = tries[8..].iter().map(|t| t.0).collect();
        assert_eq!(beside, [[1.5, 2.5], [2.5, 1.5], [3.5, 2.5], [2.5, 3.5]]);
    }

    #[test]
    fn a_door_with_a_diagonal_twin_turns_by_quarters() {
        let tries = door(2, true).tries([2.6, 3.1], [0., -0.5], 6);
        assert_eq!(tries.iter().map(|t| t.1).collect::<Vec<_>>(), [6, 0, 2, 4]);
    }

    #[test]
    fn a_door_on_a_diagonal_takes_the_tile_that_the_wall_crosses() {
        for octant in [1, 3, 5, 7] {
            let place = door(2, false).tries([2.5, 3.5], [0., -0.5], octant)[0];
            assert_eq!(place, ([2.5, 3.5], octant));
        }
    }

    #[test]
    fn the_middle_of_a_wide_door_is_under_the_pointer() {
        // It opens its own tile and the next one along X.
        let middle = [0.5, -0.5];
        let door = door(4, false);
        for octant in [0, 2, 4, 6] {
            let [x, z] = turned(middle, octant);
            let place = door.tries([4.5 + x, 5.5 + z], middle, octant)[0];
            assert_eq!(place, ([4.5, 5.5], octant));
        }
    }

    #[test]
    fn a_picture_goes_by_half_tiles() {
        let mut picture = door(0, false);
        picture.whole = false;
        assert_eq!(picture.tries([2.6, 3.1], [0., 0.], 0)[0].0, [2.5, 3.]);
        assert_eq!(picture.tries([2.8, 3.1], [0., 0.], 0)[0].0, [3., 3.]);
    }
}

#[cfg(test)]
mod saved_tests {
    use super::*;
    use crate::saved_native_reader::{
        footprints::pair, lot_queries, manager_of_object, placement::lot_mounted::tests::options,
        rooms, tool_edit::middle, READERS,
    };

    /// Nearly every wall object of the save has the wall that it needs, and
    /// the hand would put it where it is when the pointer is on its middle.
    #[test]
    #[ignore = "requires OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn a_saved_door_window_or_picture_stands_where_the_hand_would_put_it() {
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").unwrap();
        options::with_save(save.as_ref(), |package| {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let (mut held, mut diagonal, mut bare) = (0, 0, Vec::new());
            for object in reader.world.iter() {
                let id = object.guid;
                let Some(at) = rooms::changes::Placement::read(reader, id) else {
                    continue;
                };
                if object.transform.is_none_or(|t| t.parent.is_some()) {
                    continue;
                }
                let areas = pair::state(reader, id).ok().flatten();
                let Ok(Some(own)) = WallObject::read(reader, areas.as_deref(), id) else {
                    continue;
                };
                if !own.hangs() {
                    continue;
                }
                let octant = octant(at.yaw);
                let pose = reader.world.transform_pose(id).unwrap();
                let lot_id = manager_of_object(reader, id).unwrap();
                let found = lot_queries::with_world(reader, Some(package), |world| {
                    let lot = world.lot(lot_id).ok_or(Unsupported)?;
                    let from = lot.local(pose.position);
                    let refusal = own.refusal(world, lot_id, at.level, at.xz, at.yaw)?;
                    let floor = lot.floor_at(from, at.level, true)?;
                    Ok((refusal, [from.x, from.z], pose.position[1] - floor))
                });
                let (refusal, origin, height) = found.unwrap();
                if let Some(why) = refusal {
                    bare.push(format!("{id:016X} {why}"));
                    continue;
                }
                let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.01;
                let place = format!("{id:016X} octant {octant} at {:?} from {origin:?}", at.xz);
                assert!(
                    near(own.located(origin, octant), at.xz),
                    "Location of {place}"
                );
                let raised = reader.components.get(&id).map_or(0., |c| c.elevation);
                assert!((height - raised).abs() < 0.02, "{height} {raised} {place}");
                let [x, _, z] = middle(reader, id).unwrap();
                let (sin, cos) = (octant as f32 * EIGHTH).sin_cos();
                let point = [origin[0] + x * cos + z * sin, origin[1] + z * cos - x * sin];
                let first = own.tries(point, [x, z], octant)[0].0;
                let back = lot_queries::with_world(reader, Some(package), |world| {
                    own.origin(world, first, octant)
                });
                assert!(near(back.unwrap(), origin), "{back:?} for {place}");
                held += 1;
                diagonal += octant & 1;
            }
            assert!(held > 4000 && diagonal > 20, "{held} {diagonal}");
            // Three pictures of the installed lots hang on nothing.
            assert!(bare.len() <= 3, "{bare:?}");
        });
    }
}
