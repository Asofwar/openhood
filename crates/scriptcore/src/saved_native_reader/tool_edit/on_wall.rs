//! Where the hand puts an object that goes on a wall: the wall under the
//! pointer, with the object turned along it. See
//! docs/scriptcore/UserToolCommands.md.

use super::{can_place, gesture::along_ray, grid, Reader, READERS};
use crate::{
    route_plan::Unsupported,
    route_search::{world::SavedSearchWorld, world_lot::LotPoint},
    saved_native_reader::{
        camera,
        footprints::pair,
        lot_queries,
        placement::wall_fit::{octant, WallObject},
        rooms::changes::Placement,
        sight::bridge::object_bounds,
    },
};

/// Where a held object goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Aim {
    pub(crate) point: [f32; 3],
    /// Eighth turns, as the tool counts them.
    pub(crate) turn: i32,
    /// It goes on a wall.
    pub(crate) wall: bool,
}

/// The pointer that holds the object.
#[derive(Clone, Copy)]
pub(crate) struct Pointer {
    pub(crate) point: [f32; 3],
    /// It is on a wall.
    pub(crate) wall: bool,
    /// The key that takes the object off the grid.
    pub(crate) free: bool,
}

/// Where a held object goes. `turn` is the one that it has: of a new object
/// on the lot, of another one from where it stands.
pub(crate) fn aim(id: u64, pointer: Pointer, turn: i32, created: bool) -> Aim {
    match along_wall(id, pointer, turn, created) {
        Some(aim) => aim,
        None => Aim {
            point: grid::aim(id, pointer.point, pointer.free),
            turn,
            wall: pointer.wall,
        },
    }
}

/// `None` for an object that does not go on a wall.
fn along_wall(id: u64, pointer: Pointer, turn: i32, created: bool) -> Option<Aim> {
    let lot = super::lot()?;
    let package = crate::save_resource_scope::active_package().ok()??;
    let eye = camera::position();
    let (either, mut tries) = {
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        let areas = pair::state(reader, id).ok()?;
        let own = WallObject::read(reader, areas.as_deref(), id).ok()??;
        if !own.hangs() {
            return None;
        }
        let stood = (!created).then(|| Placement::read(reader, id));
        let stood = stood.flatten().map_or(0, |at| octant(at.yaw));
        let search = |world: &SavedSearchWorld<'_>| {
            let hold = Hold {
                own: &own,
                lot,
                middle: middle(reader, id).ok_or(Unsupported)?,
                stood,
                raised: reader.components.get(&id).map_or(0., |c| c.elevation),
            };
            hold.tries(world, pointer, eye, turn)
        };
        let tries = lot_queries::with_world(reader, Some(&package), search).ok()??;
        (own.either(), tries)
    };
    // The first place counts even when nothing holds the object there.
    let first = *tries.first()?;
    tries.retain(|aim| aim.wall);
    // What else stands at a place is asked without the lock.
    let free = tries
        .into_iter()
        .find(|aim| can_place(id, aim.point, created, aim.turn, false));
    Some(free.unwrap_or(Aim {
        wall: !either,
        ..first
    }))
}

/// The point of a model that the pointer holds: its middle, a third of its
/// height up.
pub(in crate::saved_native_reader) fn middle(reader: &Reader, id: u64) -> Option<[f32; 3]> {
    let object = reader.world.get(reader.world.handle_for_guid(id)?)?;
    let [low, high] = object_bounds(reader, object).ok()??;
    let height = low[1] + (high[1] - low[1]) / 3.;
    Some([
        (low[0] + high[0]) / 2.,
        height.clamp(0., 2.9999),
        (low[2] + high[2]) / 2.,
    ])
}

/// Where the pointer holds an object at this height. The ray of the pointer
/// goes on to it over the floor, but no further than the wall that it meets.
fn held(pointer: Pointer, eye: [f32; 3], height: f32) -> [f32; 3] {
    if pointer.wall && pointer.point[1] >= height {
        return pointer.point;
    }
    along_ray(pointer.point, eye, height).unwrap_or(pointer.point)
}

struct Hold<'a> {
    own: &'a WallObject,
    lot: u64,
    middle: [f32; 3],
    /// The turn on the lot from which the tool counts.
    stood: i32,
    /// Its height on the wall over the usual one.
    raised: f32,
}

impl Hold<'_> {
    /// The places for the object, the best first. `wall` tells whether the
    /// walls let it stand there.
    fn tries(
        &self,
        world: &SavedSearchWorld<'_>,
        pointer: Pointer,
        eye: [f32; 3],
        turn: i32,
    ) -> Result<Option<Vec<Aim>>, Unsupported> {
        let lot = world.lot(self.lot).ok_or(Unsupported)?;
        let from = lot.local(pointer.point);
        if !lot.contains(from) {
            return Ok(None);
        }
        let level = if pointer.wall {
            // A wall belongs to its storey up to the top.
            let [lowest, highest] = lot.level_range();
            let own = (lowest..=highest).rev();
            let mut own = own.filter(|&level| {
                let floor = lot.floor(from, level);
                floor.is_ok_and(|floor| f64::from(from.y) >= floor)
            });
            own.next().unwrap_or(lowest)
        } else {
            lot.nearest_level(from, true)?
        };
        let [x, height, z] = self.middle;
        let height = lot.floor_at(from, level, true)? + height + self.raised;
        let held = lot.local(held(pointer, eye, height));
        let mut tries = Vec::new();
        for (at, octant) in self.own.tries([held.x, held.z], [x, z], self.stood + turn) {
            let angle = octant as f32 * std::f32::consts::FRAC_PI_4;
            let [x, z] = self.own.origin(world, at, octant)?;
            let to = LotPoint { x, y: 0., z };
            if !lot.contains(to) {
                continue;
            }
            let located = self.own.located([x, z], octant);
            let refusal = self.own.unmet(world, self.lot, level, located, angle)?;
            let [x, _, z] = lot.world_point(to);
            tries.push(Aim {
                point: [x, lot.floor_at(to, level, true)? + self.raised, z],
                turn: (octant - self.stood).rem_euclid(8),
                wall: refusal.is_none(),
            });
        }
        Ok(Some(tries))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        display_levels,
        saved_native_reader::{manager_of_object, placement::lot_mounted::tests::options},
    };

    /// A pointer high on a wall would hold a door behind it, where another wall
    /// takes the door.
    #[test]
    fn a_wall_ends_the_ray_that_holds_an_object() {
        let eye = [0., 9., 0.];
        let at = |point, wall| {
            let pointer = Pointer {
                point,
                wall,
                free: false,
            };
            held(pointer, eye, 1.)
        };
        assert_eq!(at([5., 2., 0.], true), [5., 2., 0.]);
        // The foot of the wall holds it before the wall, as the floor does.
        assert_eq!(at([9., 0., 0.], true), [8., 1., 0.]);
        assert_eq!(at([9., 0., 0.], false), [8., 1., 0.]);
        // The floor of a lower storey is seen through no wall.
        assert_eq!(at([5., 5., 0.], false), [10., 1., 0.]);
    }

    /// The doors and windows of a house, taken by the hand and held over their
    /// own walls.
    #[test]
    #[ignore = "requires OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn a_held_door_turns_along_the_wall_and_stands_nowhere_else() {
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").unwrap();
        options::with_save(save.as_ref(), |_| {
            let held: Vec<_> = {
                let readers = READERS.lock().unwrap();
                let reader = readers.active.as_ref().unwrap();
                let doors = reader.world.iter().filter_map(|object| {
                    let own = WallObject::read(reader, None, object.guid).ok()??;
                    let at = Placement::read(reader, object.guid)?;
                    let pose = reader.world.transform_pose(object.guid)?;
                    let free = object.transform?.parent.is_none() && at.level == 0;
                    (free && own.opens()).then(|| {
                        let lot = manager_of_object(reader, object.guid).unwrap();
                        (object.guid, lot, pose, middle(reader, object.guid).unwrap())
                    })
                });
                doors.take(80).collect()
            };
            assert!(held.len() > 40);
            let (mut home, mut across, mut away) = (0, 0, 0);
            for &(id, lot, pose, [x, y, z]) in &held {
                display_levels::set_active(lot);
                // At the height where the pointer holds it no camera is asked.
                let pointer = Pointer {
                    point: pose.transform_point([x, y, z]),
                    wall: true,
                    free: false,
                };
                let near = |at: [f32; 3]| {
                    (at[0] - pose.position[0]).hypot(at[2] - pose.position[2]) < 0.02
                };
                let still = aim(id, pointer, 0, false);
                home += u32::from(still.wall && still.turn == 0 && near(still.point));
                // Turned by a quarter it comes back to the wall.
                let turned = aim(id, pointer, 2, false);
                across += u32::from(turned.wall && turned.turn % 4 == 0);
                assert!(!can_place(id, pose.position, false, 2, false), "{id:016X}");
                // A metre and a half before the wall nothing holds it.
                let off = pose.transform_point([0., 0., 1.5]);
                away += u32::from(!can_place(id, off, false, 0, false));
            }
            display_levels::reset();
            // Another wall can be nearer in a corner, and two doors of the
            // save stand a hair inside something else.
            let counts = format!("{home} home, {across} back, {away} away");
            assert!(home >= 78 && across >= 70 && away >= 78, "{counts}");
        });
    }

    /// A key moves a held picture up. It stays there once it hangs again, an
    /// undo brings it down, and one that the hand lets go returns as it was.
    #[test]
    #[ignore = "requires OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn a_picture_raised_in_the_hand_keeps_its_height_where_it_hangs() {
        use crate::saved_native_reader::{lot_state::hand, tool_edit, wall_placement};
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").unwrap();
        options::with_save(save.as_ref(), |_| {
            let hanging: Vec<_> = {
                let readers = READERS.lock().unwrap();
                let reader = readers.active.as_ref().unwrap();
                let objects = reader.world.iter().filter_map(|object| {
                    let own = WallObject::read(reader, None, object.guid).ok()??;
                    let loose = object.transform?.parent.is_none();
                    let lot = manager_of_object(reader, object.guid)?;
                    let at = Placement::read(reader, object.guid)?;
                    (loose && own.hangs() && !own.opens() && at.level == 1)
                        .then_some((object.guid, lot))
                });
                objects.collect()
            };
            let state = |id: u64| {
                let readers = READERS.lock().unwrap();
                let reader = readers.active.as_ref().unwrap();
                let at = Placement::read(reader, id).unwrap();
                let y = reader.world.transform_pose(id).unwrap().position[1];
                let raised = reader.components.get(&id).map_or(0., |c| c.elevation);
                (y, raised, at.level)
            };
            let hold = |id| hand::hold(READERS.lock().unwrap().active.as_mut().unwrap(), id);
            let mut seen = 0;
            for (id, lot) in hanging {
                display_levels::set_active(lot);
                let before = state(id);
                hold(id);
                let Ok(by) = wall_placement::raise(id, false) else {
                    hold(0);
                    assert_eq!(state(id), before);
                    continue;
                };
                assert!((by + 0.2).abs() < 1e-4);
                hold(0);
                assert_eq!(state(id), before, "{id:016X} let go");

                hold(id);
                wall_placement::raise(id, false).unwrap();
                let [x, y, z] = crate::saved_native_reader::object_position(id);
                assert!(tool_edit::move_by_hand(lot, id, [x, y - 0.2, z]));
                hold(0);
                let after = state(id);
                // The storey is still the one that it hangs on.
                assert_eq!(after.2, before.2, "{id:016X}");
                assert!((after.0 - before.0 + 0.2).abs() < 1e-3, "{id:016X}");
                assert!((after.1 - before.1 + 0.2).abs() < 1e-3, "{id:016X}");
                tool_edit::change_history(false);
                assert_eq!(state(id), before, "{id:016X} undone");
                seen += 1;
                if seen == 20 {
                    break;
                }
            }
            display_levels::reset();
            assert_eq!(seen, 20);
        });
    }
}
