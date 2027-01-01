//! Live wall and floor openings and the two separate door notifications.

use anyhow::{anyhow, Result};
use oh_formats::{
    objd::{self, Cutout},
    types,
};
use oh_world::lot_build::{Opening, Snapshot};
use std::collections::BTreeMap;

use super::{portals, query, record_unimplemented, READERS};
use crate::saved_native_reader::{manager_of_object, record_unimplemented_in, Reader};

#[derive(Default)]
struct Changes {
    revision: u64,
    force: bool,
    cleared: bool,
    // A wall and a floor owned by the same object have independent lifetimes.
    rows: BTreeMap<(u64, u32), Vec<Opening>>,
}

impl Changes {
    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1).max(1);
    }

    fn replace(&mut self, owner: u64, kind: Cutout, mut rows: Vec<Opening>) {
        let clear = match kind {
            Cutout::Wall => Opening::CLEAR_WALL,
            Cutout::Floor => Opening::CLEAR_FLOOR,
        };
        if rows.is_empty() {
            rows.push(Opening {
                owner,
                kind: clear,
                ..Opening::default()
            });
        }
        let key = (owner, clear);
        if self.rows.get(&key) != Some(&rows) {
            self.rows.insert(key, rows);
            self.changed();
        }
    }

    fn snapshot(&self, previous: u64) -> Option<Snapshot> {
        (previous != self.revision).then(|| Snapshot {
            revision: self.revision,
            cleared: self.cleared,
            openings: self.rows.values().flatten().copied().collect(),
        })
    }
}

#[derive(Default)]
pub(crate) struct State(BTreeMap<u64, Changes>);

impl State {
    /// Whether scripts asked for a check of every door of the lot.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub(super) fn doors_forced(&self, id: u64) -> bool {
        self.0.get(&id).is_some_and(|lot| lot.force)
    }

    /// The doors are asked about by [`super::door_sight::rule`], so the building has not
    /// changed.
    pub(super) fn force_doors(&mut self, id: u64, enabled: bool) {
        self.0.entry(id).or_default().force = enabled;
    }

    pub(super) fn bulldozed(&mut self, id: u64) {
        let lot = self.0.entry(id).or_default();
        lot.rows.clear();
        lot.cleared = true;
        lot.changed();
    }

    /// The streams of the lot hold another building, so the scene must not
    /// clear it as it does a bulldozed one.
    pub(in crate::saved_native_reader) fn built(&mut self, id: u64) {
        if let Some(lot) = self.0.get_mut(&id) {
            lot.rows.clear();
            lot.cleared = false;
            lot.changed();
        }
    }

    /// The scene reads the streams of the lot again. They hold what stands
    /// there since the demolition, so nothing is left to clear.
    pub(in crate::saved_native_reader) fn read_again(&mut self, id: u64) {
        if let Some(lot) = self.0.get_mut(&id).filter(|lot| lot.cleared) {
            lot.cleared = false;
            lot.changed();
        }
    }
}

pub(crate) fn frame(id: u64, previous: u64) -> Option<Snapshot> {
    let readers = READERS.lock().ok()?;
    let state = &readers.active.as_ref()?.build_changes;
    state.0.get(&id)?.snapshot(previous)
}

pub(crate) fn force_doors(id: u64, enabled: bool) {
    query(
        "World_LotSetForceDoorVisibilityCheckImpl",
        id,
        |reader, _| {
            reader.build_changes.force_doors(id, enabled);
            Ok(())
        },
    );
}

/// A false argument suppresses the notification. It does not unlock the door.
pub(crate) fn door_lock(guid: u64, notify: bool) {
    if !notify {
        return;
    }
    let Some(id) = READERS
        .lock()
        .ok()
        .and_then(|r| manager_of_object(r.active.as_ref()?, guid))
    else {
        return;
    };
    query("World_DoorLockStateChangedImpl", id, |reader, package| {
        let sides = portals(reader, package, id, |map| {
            Ok(map
                .lot
                .connectivity
                .portal_list
                .iter()
                .filter(|p| p.owner == guid)
                .flat_map(|p| p.sides)
                .collect::<Vec<_>>())
        })?;
        if !sides.is_empty() {
            reader.portal_edits.lock_changed(id, &sides);
            reader.routes.cache = Default::default();
        }
        Ok(())
    })
}

/// Where an object stands on its lot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::saved_native_reader) struct Placement {
    pub(in crate::saved_native_reader) owner: u64,
    lot: u64,
    pub(in crate::saved_native_reader) xz: [f32; 2],
    pub(in crate::saved_native_reader) level: i32,
    pub(in crate::saved_native_reader) yaw: f32,
    flags: u32,
}

/// A point of an object's own frame on the lot.
pub(in crate::saved_native_reader) fn placed(xz: [f32; 2], yaw: f32, [x, z]: [f32; 2]) -> [f32; 2] {
    let (s, c) = yaw.sin_cos();
    [xz[0] + c * x + s * z, xz[1] + c * z - s * x]
}

impl Placement {
    #[cfg(test)]
    pub(in crate::saved_native_reader) fn at(xz: [f32; 2], yaw: f32) -> Self {
        Self {
            owner: 1,
            lot: 1,
            xz,
            level: 0,
            yaw,
            flags: 0,
        }
    }

    /// The rectangle that this object cuts out of a floor, unless it is off.
    pub(in crate::saved_native_reader) fn cut(
        self,
        cut: objd::FloorCutout,
    ) -> Option<[[f32; 2]; 4]> {
        (self.flags & (1 << 11) == 0).then(|| cut.corners().map(|v| placed(self.xz, self.yaw, v)))
    }

    pub(in crate::saved_native_reader) fn read(reader: &Reader, owner: u64) -> Option<Self> {
        let lot = manager_of_object(reader, owner)?;
        if !reader.lot_ids.contains(&lot) {
            return None;
        }
        let obj = reader.world.get(reader.world.handle_for_guid(owner)?)?;
        let location = obj.location?;
        let frame = reader
            .routing
            .as_ref()?
            .lots
            .iter()
            .find(|l| l.id() == lot)?;
        let pose = reader.world.world_pose(owner)?;
        let front = frame.world_to_local(pose.transform_point([0., 0., 1.]));
        let centre = frame.world_to_local(pose.position);
        let yaw = (front[0] - centre[0]).atan2(front[2] - centre[2]);
        let xz = [location.x, location.z];
        (xz.into_iter().all(f32::is_finite) && yaw.is_finite()).then_some(Self {
            lot,
            owner,
            xz,
            level: location.level,
            yaw,
            flags: location.flags,
        })
    }

    /// The nearest eighth turn.
    pub(in crate::saved_native_reader) fn octant(self) -> i32 {
        ((self.yaw / std::f32::consts::FRAC_PI_4).round_ties_even() as i32).rem_euclid(8)
    }

    fn wall(self, product: &objd::Object) -> Vec<Opening> {
        let cuts = &product.wall_cutouts;
        let kind = if product.is_window() {
            Opening::WINDOW
        } else {
            Opening::WALL
        };
        let octant = self.octant();
        let mut rows = Vec::new();
        for (index, cut) in cuts.iter().enumerate() {
            let Some(mask) = cut.mask else { continue };
            if cuts[..index].iter().any(|prev| {
                prev.mask == cut.mask
                    && prev.storey == cut.storey
                    && prev.start == cut.end
                    && prev.end == cut.start
            }) {
                continue;
            }
            let line = objd::wall_cut_line(cuts, product.passage_width, index, self.xz, octant);
            let level = self.level.checked_add(cut.storey);
            if let Some(([a, b], level)) = line.zip(level) {
                rows.push(
                    Opening {
                        owner: self.owner,
                        level,
                        kind,
                        a,
                        b,
                        ..Opening::default()
                    }
                    .with_mask(mask),
                );
            }
        }
        rows
    }

    fn floor(self, cut: objd::FloorCutout) -> Option<Opening> {
        let a = placed(self.xz, self.yaw, cut.offset);
        Some(
            Opening {
                owner: self.owner,
                level: self.level.checked_add(cut.storey)?,
                kind: Opening::FLOOR,
                a,
                b: cut.size,
                yaw: self.yaw,
                ..Opening::default()
            }
            .with_mask(cut.mask?),
        )
    }
}

fn update(reader: &mut Reader, guid: u64, explicit: Option<Cutout>, on: bool) -> Result<()> {
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return Ok(());
    };
    if explicit == Some(Cutout::Floor) {
        reader.world.set_floor_cutout_enabled(handle, on);
    }
    let Some(pose) = Placement::read(reader, guid) else {
        return Ok(());
    };
    let Some(key) = reader
        .world
        .get(handle)
        .and_then(|o| o.catalog)
        .filter(|k| k.type_id == types::OBJD)
    else {
        return Ok(());
    };
    let Some(bytes) = crate::object_factory::saved_or_catalog(key)? else {
        return Ok(());
    };
    let product = objd::catalog_entry(&bytes)?;
    let Some(kind) = explicit.or(product.cutout) else {
        return Ok(());
    };
    let rows = match kind {
        Cutout::Wall if on => pose.wall(&product),
        Cutout::Floor if on && pose.flags & (1 << 11) == 0 => objd::floor_cutout(&bytes)?
            .and_then(|c| pose.floor(c))
            .into_iter()
            .collect(),
        _ => Vec::new(),
    };
    reader
        .build_changes
        .0
        .entry(pose.lot)
        .or_default()
        .replace(guid, kind, rows);
    Ok(())
}

fn apply(guid: u64, explicit: Option<Cutout>, enabled: bool, name: &'static str) {
    let run = || -> Result<()> {
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("saved reader lock poisoned"))?;
        if let Some(reader) = readers.active.as_mut() {
            update(reader, guid, explicit, enabled)?;
        }
        Ok(())
    };
    if run().is_err() {
        record_unimplemented(name);
    }
}

pub(crate) fn wall(guid: u64, enabled: bool) {
    apply(
        guid,
        Some(Cutout::Wall),
        enabled,
        "World_SetWallCutoutStateForObjectImpl",
    );
}

pub(crate) fn floor(guid: u64, enabled: bool) {
    apply(
        guid,
        Some(Cutout::Floor),
        enabled,
        "World_SetFloorCutoutStateForObjectImpl",
    );
}

pub(crate) fn spatial(guid: u64, entry: &'static str) {
    apply(
        guid,
        None,
        entry == "Objects_DoPostReachingValidSpatialConfiguration",
        entry,
    );
}

/// Cuts the wall or floor where an object that a tool placed, moved or
/// restored now stands. What the hand holds cuts nothing.
pub(crate) fn follow(reader: &mut Reader, guid: u64) {
    let stands = !reader.hand.holds(guid);
    refresh(reader, guid, stands);
}

/// Closes the cut of an object that is about to leave its lot.
pub(crate) fn close(reader: &mut Reader, guid: u64) {
    refresh(reader, guid, false);
}

fn refresh(reader: &mut Reader, guid: u64, open: bool) {
    if update(reader, guid, None, open).is_err() {
        record_unimplemented_in(reader, "wall or floor cut of an object that a tool moved");
    }
    remember(reader, guid, open);
}

/// Location says whether the cut is open, and the save keeps it: the
/// original opens the cut of a loaded object only then. The calls of
/// scripts leave it alone.
fn remember(reader: &mut Reader, guid: u64, open: bool) {
    const OPEN: u32 = 2;
    let on_lot = manager_of_object(reader, guid).is_some_and(|lot| reader.lot_ids.contains(&lot));
    let object = reader.world.handle_for_guid(guid);
    let object = object.and_then(|handle| reader.world.get(handle));
    let Some((group, mut at)) = object
        .filter(|_| on_lot)
        .and_then(|object| Some((object.group, object.location?)))
    else {
        return;
    };
    at.flags = (at.flags & !OPEN) | if open { OPEN } else { 0 };
    // Only a place that is not finite is refused, and no move leaves one.
    let _ = reader.world.set_placement(guid, group, at);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutout_is_relative_to_its_owner_and_disabled_rows_are_stable() {
        let p = Placement {
            owner: 123,
            lot: 17,
            xz: [5., 7.],
            level: -1,
            yaw: std::f32::consts::FRAC_PI_2,
            flags: 0,
        };
        let mask = super::super::build::key(55, 9, 7);
        let open = p
            .floor(objd::FloorCutout {
                mask: Some(mask),
                storey: 1,
                size: [3., 2.],
                offset: [0., 2.],
            })
            .unwrap();
        assert_eq!(open.level, 0);
        assert!((open.a[0] - 7.).abs() < 1e-5);
        assert_eq!(open.mask(), Some(mask));
        let mut change = Changes::default();
        change.replace(123, Cutout::Floor, vec![open]);
        let current = change.revision;
        change.replace(123, Cutout::Floor, vec![open]);
        assert!(change.snapshot(current).is_none());
        change.replace(123, Cutout::Wall, vec![]);
        let frame = change.snapshot(current).unwrap();
        assert!(frame.openings.contains(&open));
        assert_eq!(frame.openings[0].kind, Opening::CLEAR_WALL);
        change.replace(123, Cutout::Floor, vec![]);
        assert_eq!(
            change.snapshot(current).unwrap().openings[1].kind,
            Opening::CLEAR_FLOOR
        );
    }

    #[test]
    fn the_upper_rows_of_a_stable_door_cut_the_wall_above_it() {
        let mask = super::super::build::key(55, 9, 7);
        let row = |x: f32, storey| objd::DirectedWallCutout {
            start: [x, -0.5],
            end: [-x, -0.5],
            storey,
            mask_key_index: 1,
            mask: Some(mask),
        };
        let door = objd::Object {
            wall_cutouts: vec![row(-0.5, 0), row(0.5, 0), row(-0.5, 1), row(0.5, 1)],
            passage_width: 1,
            ..objd::Object::default()
        };
        let mut stands = Placement::at([5.5, 7.5], 0.);
        stands.level = -1;
        let rows = stands.wall(&door);
        assert_eq!(rows.iter().map(|r| r.level).collect::<Vec<_>>(), [-1, 0]);
        assert!(rows.iter().all(|r| (r.a, r.b) == ([5., 7.], [6., 7.])));
    }
}
