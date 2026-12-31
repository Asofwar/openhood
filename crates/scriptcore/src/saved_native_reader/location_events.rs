//! `OnObjectLotUpdate` and `OnObjectPendingDestruction`.
//!
//! The Location component tells the scripts when an object changes its lot,
//! level or room, inside the native call that moved it. The reader cannot call
//! a script while it is locked, so a change is queued here and delivered when
//! the call has released its locks, before the call returns to the script.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ops::Deref;

use oh_world::native_objects::GuidMap;

use super::SavedPlacedLocation;
use crate::tracked::Tracked;

/// Lot, level and room as `Objects_GetLocation` answers them.
type Placement = (u64, i32, i32);

/// A point without a room sector is in room 0, as outdoors.
#[cfg(native_stubs)]
fn placement(placed: &SavedPlacedLocation) -> Placement {
    let room = placed.room.map_or(0, i32::from);
    (placed.lot, placed.level, room)
}

thread_local! {
    /// This thread queued a change that it has not delivered.
    static TOUCHED: Cell<bool> = const { Cell::new(false) };
}

/// The resolved placements, with the changes not yet told to the scripts.
#[derive(Default)]
pub(crate) struct Locations {
    placed: Tracked<GuidMap<SavedPlacedLocation>>,
    changed: VecDeque<u64>,
    /// The rugs that moved, for their order on the lot.
    #[cfg(native_stubs)]
    pub(super) rugs: super::rug_order::Touched,
    /// The last placement the scripts could know. `None` before the scripts
    /// start: the load reads every location itself. An inner `None` is a
    /// saved object whose placement was not resolved.
    reported: Option<HashMap<u64, Option<Placement>>>,
}

impl From<HashMap<u64, SavedPlacedLocation>> for Locations {
    fn from(placed: HashMap<u64, SavedPlacedLocation>) -> Self {
        let mut locations = Self::default();
        *locations.placed = placed.into_iter().collect();
        locations
    }
}

impl Deref for Locations {
    type Target = GuidMap<SavedPlacedLocation>;

    fn deref(&self) -> &Self::Target {
        &self.placed
    }
}

impl Locations {
    /// Changes whenever a placement may have changed.
    #[cfg(native_stubs)]
    pub(crate) fn revision(&self) -> u64 {
        self.placed.revision()
    }

    pub(crate) fn insert(&mut self, guid: u64, placed: SavedPlacedLocation) {
        if self.placed.get(&guid) != Some(&placed) {
            self.placed.insert(guid, placed);
            self.touch(guid);
        }
    }

    pub(crate) fn remove(&mut self, guid: &u64) -> Option<SavedPlacedLocation> {
        // An object can go that had no placement of its own.
        #[cfg(native_stubs)]
        self.rugs.touch(*guid);
        let old = self.placed.remove(guid)?;
        self.touch(*guid);
        Some(old)
    }

    #[cfg(native_stubs)]
    #[cfg(test)]
    pub(crate) fn get_mut(&mut self, guid: &u64) -> Option<&mut SavedPlacedLocation> {
        if self.placed.contains_key(guid) {
            self.touch(*guid);
        }
        self.placed.get_mut(guid)
    }

    /// Place a copy that starts with the location of its source. Copying the
    /// component notifies nobody.
    #[cfg(native_stubs)]
    pub(super) fn copy(&mut self, guid: u64, placed: SavedPlacedLocation) {
        if let Some(reported) = &mut self.reported {
            reported.insert(guid, Some(placement(&placed)));
        }
        self.placed.insert(guid, placed);
    }

    /// The object has another root now, or entered or left its manager.
    pub(super) fn moved(&mut self, guid: u64) {
        self.touch(guid);
    }

    fn touch(&mut self, guid: u64) {
        #[cfg(native_stubs)]
        self.rugs.touch(guid);
        if self.reported.is_some() && self.changed.back() != Some(&guid) {
            self.changed.push_back(guid);
            TOUCHED.with(|touched| touched.set(true));
        }
    }
}

#[cfg(native_stubs)]
pub(crate) use delivery::*;

#[cfg(native_stubs)]
mod delivery {
    use super::{placement, Placement, TOUCHED};
    use crate::saved_native_reader::{refuse_place_in, Reader, READERS};
    use crate::script_events;
    use oh_world::native_objects::NativeLocation;

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(crate) struct LotUpdate {
        pub(crate) object: u64,
        pub(crate) lot: u64,
        pub(crate) level: i32,
        pub(crate) room: i32,
    }

    /// Delivers the queued updates when a generated entry point returns.
    pub(crate) struct OnReturn;

    impl Drop for OnReturn {
        fn drop(&mut self) {
            flush();
        }
    }

    /// Start reporting. Later changes are compared with the present state.
    pub(crate) fn start(reader: &mut Reader) {
        let reported = reader
            .world
            .iter()
            .filter_map(|object| {
                let location = object.location?;
                let resolved = resolve(reader, object.guid, location);
                Some((object.guid, resolved.map(|(now, _)| now)))
            })
            .collect();
        reader.locations.changed.clear();
        reader.locations.reported = Some(reported);
    }

    /// Deliver what this thread queued. The caller must hold no reader lock.
    pub(crate) fn flush() {
        if TOUCHED.with(|touched| touched.replace(false)) {
            drain();
        }
    }

    /// Deliver every queued update, whichever thread queued it.
    pub(crate) fn drain() {
        // A handler can move or destroy objects. Its native calls deliver
        // their own updates first, so each one is read just before it is sent.
        while let Some(update) = take() {
            script_events::object_event(17, update.object, update.lot, update.level, update.room);
        }
    }

    fn take() -> Option<LotUpdate> {
        next(READERS.lock().ok()?.active.as_mut()?)
    }

    /// The next change of lot, level or room, a parent before its children.
    pub(crate) fn next(reader: &mut Reader) -> Option<LotUpdate> {
        while let Some(guid) = reader.locations.changed.pop_front() {
            let Some(object) = reader
                .world
                .handle_for_guid(guid)
                .and_then(|handle| reader.world.get(handle))
            else {
                if let Some(reported) = &mut reader.locations.reported {
                    reported.remove(&guid);
                }
                continue;
            };
            let resolved = object
                .location
                .and_then(|location| resolve(reader, guid, location));
            // An attached object takes the location of its root.
            let children: Vec<_> = reader.world.children(guid).map(|c| c.guid).collect();
            for child in children.into_iter().rev() {
                reader.locations.changed.push_front(child);
            }
            let Some((now, room_known)) = resolved else {
                continue;
            };
            let reported = reader.locations.reported.as_mut()?;
            // An object created after the start is outside all lots.
            let before = reported.insert(guid, Some(now)).unwrap_or(Some(OUTSIDE));
            if !differs(before, now) || !scripted(reader, guid) {
                continue;
            }
            if !room_known {
                // The lot is certain, so the scripts still learn about it.
                let check = format!("room lot={:016X} level={}", now.0, now.1);
                refuse_place_in(reader, "OnObjectLotUpdate", guid, &check);
            }
            let (lot, level, room) = now;
            return Some(LotUpdate {
                object: guid,
                lot,
                level,
                room,
            });
        }
        None
    }

    /// The history of the build tools keeps a removed object in the world, but
    /// no manager holds it: it is on no lot until an undo returns it. The flag
    /// is false when the room could not be read.
    fn resolve(reader: &Reader, guid: u64, location: NativeLocation) -> Option<(Placement, bool)> {
        if reader.unmanaged.get(&guid) == Some(&true) {
            return Some((OUTSIDE, true));
        }
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        let placed = reader.location_fields(object, location)?;
        Some((placement(&placed), placed.room.is_some()))
    }

    const OUTSIDE: Placement = (0, i32::MAX, -1);

    /// Level and room have no meaning outside the lots.
    fn differs(before: Option<Placement>, now: Placement) -> bool {
        before.map_or(true, |before| before != now && (before.0, now.0) != (0, 0))
    }

    /// Only an object with a Script component is reported.
    fn scripted(reader: &Reader, guid: u64) -> bool {
        if reader.disabled_scripts.contains(&guid) {
            return false;
        }
        match reader.dynamic.get(&guid) {
            Some(dynamic) => dynamic.script.is_some(),
            None => reader
                .world
                .handle_for_guid(guid)
                .and_then(|handle| reader.world.get(handle))
                .is_some_and(|object| object.managed_record.is_some()),
        }
    }

    /// The lot that `OnObjectPendingDestruction` names for a scripted object
    /// with a Location, zero outside all lots.
    pub(crate) fn lot_before_destruction(reader: &Reader, guid: u64) -> Option<u64> {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        let location = object.location.filter(|_| scripted(reader, guid))?;
        resolve(reader, guid, location)
            .map(|((lot, _, _), _)| lot)
            .or_else(|| Some(reader.locations.get(&guid)?.lot))
    }

    /// Finish objects that one operation destroyed under the reader lock.
    /// Removing a proxy can immediately enter another native call.
    pub(crate) fn finish_removed(removed: &[u64], entry: &'static str) {
        crate::saved_native_reader::finish_destroyed_sounds(removed);
        for &guid in removed {
            crate::object_factory::remove_managed_proxy(guid, entry);
        }
    }

    /// Tell the scripts that `guid` is about to be destroyed. Their handler
    /// looks the object up, so it must still be complete, and may destroy it.
    pub(crate) fn pending_destruction(guid: u64) {
        let lot = READERS.lock().ok().and_then(|readers| {
            let reader = readers.active.as_ref()?;
            lot_before_destruction(reader, guid)
        });
        if let Some(lot) = lot {
            script_events::object_event(19, guid, lot, 0, 0);
        }
    }

    /// The scripts took these objects off their lots, but the destruction was
    /// refused. Report the lot of each one that is left again.
    pub(crate) fn restore_survivors(announced: &[u64]) {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        for &guid in announced {
            if reader.world.handle_for_guid(guid).is_none() {
                continue;
            }
            if let Some(reported) = &mut reader.locations.reported {
                reported.insert(guid, Some(OUTSIDE));
            }
            reader.locations.moved(guid);
        }
    }
}

#[cfg(all(test, native_stubs))]
pub(crate) mod tests;
