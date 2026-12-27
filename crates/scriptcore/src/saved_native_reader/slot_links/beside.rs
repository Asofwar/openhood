//! The lot and the height of objects that stand beside the lot of their root.
//!
//! An object whose holder was destroyed can end up there: its place in the
//! slot becomes its place in the world, mostly next to the world's origin.
//! The original computes its Location no more, so the lot and the height above
//! the floor stay as they were. What is hung on such an object later gets a
//! Location of its own.

use std::sync::Arc;

use super::super::{location_root, lot_among, motion, Reader, SavedPlacedLocation};

/// What the original's Location of an object beside its root's lot says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::saved_native_reader) enum Beside {
    /// It names this lot and a height above the floor there.
    Kept { lot: u64, height: f32 },
    /// It names no lot.
    NoLot,
}

fn package() -> Option<Arc<oh_dbpf::Package>> {
    crate::save_resource_scope::active_package().ok().flatten()
}

/// Whether the object stands outside the frame of the lot. False when that is
/// not known.
fn stands_beside(reader: &Reader, guid: u64, lot: u64) -> bool {
    let holds = || {
        let position = reader.world.transform_pose(guid)?.position;
        crate::save_handles::lot_frame_holds(&package()?, lot, position).ok()
    };
    holds() == Some(false)
}

/// The entry of the object, as long as it still stands beside `lot`.
pub(in crate::saved_native_reader) fn entry(
    reader: &Reader,
    guid: u64,
    lot: u64,
) -> Option<Beside> {
    let entry = *reader.beside.get(&guid)?;
    stands_beside(reader, guid, lot).then_some(entry)
}

/// The height above the floor of `lot` that such an object keeps.
pub(in crate::saved_native_reader) fn height(reader: &Reader, guid: u64, lot: u64) -> Option<f32> {
    match entry(reader, guid, lot)? {
        Beside::Kept { lot: own, height } if own == lot => Some(height),
        _ => None,
    }
}

fn subtree(reader: &Reader, root: u64) -> Vec<u64> {
    let mut found = vec![root];
    let mut next = 0;
    while let Some(&guid) = found.get(next) {
        found.extend(reader.world.children(guid).map(|child| child.guid));
        next += 1;
    }
    found
}

/// Where an object stood before its holder was destroyed.
pub(super) struct Former {
    guid: u64,
    place: Option<(u64, i32)>,
    position: Option<[f32; 3]>,
    entry: Option<Beside>,
}

/// What hangs on the object, directly or not.
pub(super) fn before_release(reader: &Reader, owner: u64) -> Vec<Former> {
    let hanging = subtree(reader, owner).into_iter().skip(1);
    let former = hanging.map(|guid| {
        let (lot, level) = motion::standing_place(reader, guid);
        Former {
            guid,
            place: lot.filter(|&lot| lot != 0).zip(level),
            position: reader.world.transform_pose(guid).map(|pose| pose.position),
            entry: reader.beside.get(&guid).copied(),
        }
    });
    former.collect()
}

/// Keeps the height of everything that the release has put beside its lot.
pub(super) fn after_release(reader: &mut Reader, former: Vec<Former>) {
    for Former {
        guid,
        place,
        position,
        entry,
    } in former
    {
        let kept = || {
            let (lot, level) = place.filter(|&(lot, _)| stands_beside(reader, guid, lot))?;
            let (package, position) = (package()?, position?);
            if !crate::save_handles::lot_frame_holds(&package, lot, position).ok()? {
                return None;
            }
            // The original registers a footprint without a level on level 0.
            let level = if level == i32::MAX { 0 } else { level };
            let height =
                crate::save_handles::height_above_level_on_lot(&package, lot, position, level);
            Some(Beside::Kept {
                lot,
                height: height.ok()?,
            })
        };
        // One that stood beside its lot already keeps what it had.
        if let Some(entry) = kept().or(entry) {
            reader.beside.insert(guid, entry);
        }
    }
}

/// An object was hung on a holder. When the root of the holder stands beside
/// its lot, the original computes the Location of the object and of what hangs
/// on it anew. Beyond the edge of the world each takes the lot and the height
/// of the root. Within the world it takes the lot at its own place, and with
/// none there its footprint is registered nowhere.
pub(super) fn after_attach(reader: &mut Reader, child: u64) {
    let world = &reader.world;
    let object = world.handle_for_guid(child).and_then(|h| world.get(h));
    let Some(root) = object
        .and_then(|object| location_root(reader, object))
        .map(|root| root.guid)
    else {
        return;
    };
    let Some(lot) = motion::standing_place(reader, root)
        .0
        .filter(|&lot| lot != 0 && stands_beside(reader, root, lot))
    else {
        return;
    };
    let Some(routing) = reader.routing.as_ref() else {
        return;
    };
    let Some([min_x, min_z, max_x, max_z]) = routing.extents else {
        return;
    };
    let of_root = height(reader, root, lot);
    let mut entries = Vec::new();
    for guid in subtree(reader, child) {
        let Some(pose) = reader.world.transform_pose(guid) else {
            continue;
        };
        let [x, _, z] = pose.position;
        let entry = if x >= min_x && z >= min_z && x < max_x && z < max_z {
            // Another lot there is not modelled: the height stays unknown.
            let elsewhere = lot_among(&routing.lots, pose.position) == Ok(None);
            elsewhere.then_some(Beside::NoLot)
        } else {
            of_root.map(|height| Beside::Kept { lot, height })
        };
        entries.extend(entry.map(|entry| (guid, entry)));
    }
    for (guid, entry) in entries {
        reader.beside.insert(guid, entry);
        if entry == Beside::NoLot {
            motion::leave_lot(reader, guid);
            let nowhere = SavedPlacedLocation::outside(i32::MAX);
            reader.locations.insert(guid, nowhere);
        }
    }
}
