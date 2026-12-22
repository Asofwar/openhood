//! Route slot matrices and the owner's catalog constraints.
//!
//! Only immutable resource data is shared by key. An enabled flag is per
//! object, including when two objects reference the same table.

use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{hash_map::Entry, HashMap},
};

use oh_dbpf::Tgi;
use oh_formats::{lot::StaticSlot, objd};

#[cfg(native_stubs)]
use super::world_portal_sync::CurrentLot;
use super::{
    goal_slot::transform_row,
    planner::{portal_cost::PortalObject, portal_search::NodePoint},
    world::SavedSearchWorld,
    world_lot::LotView,
    world_lot_goals::lot_to_world,
};
use crate::route_plan::Unsupported;

#[cfg(native_stubs)]
mod edges;
mod obstruction;
mod ray;
mod shell;
#[cfg(native_stubs)]
mod stairs;

type Matrix = [[f32; 4]; 4];

/// The query words of OBJDs by key, `None` for a key no package holds.
pub(crate) type CatalogCache = RefCell<HashMap<Tgi, Option<objd::Routing>>>;

#[derive(Default)]
pub(super) struct SlotData {
    catalogs: CatalogCache,
    tables: RefCell<HashMap<Tgi, Vec<StaticSlot>>>,
    platforms: RefCell<HashMap<u64, Vec<u64>>>,
}

impl SavedSearchWorld<'_> {
    fn slot_lot(&self, object: u64) -> Option<u64> {
        let state = self.objects.get(self.objects.handle_for_guid(object)?)?;
        let location = state.location?;
        #[cfg(native_stubs)]
        if let Some(reader) = self.reader {
            return reader.locations.get(&object).map(|placed| placed.lot);
        }
        // In an unmounted package, ordinary lot groups retain their lot IDs.
        (location.level != i32::MAX).then_some(state.group)
    }

    /// Match default ends in world space, then determine the entry side
    /// independently in lot space. Only the selected end's X/Z replace the slot.
    pub(super) fn snap_slot(
        &self,
        point: [f32; 4],
        object: u64,
        slot_type: u32,
    ) -> Result<[f32; 4], Unsupported> {
        self.portal_slot(point, object, slot_type, false)
    }

    /// Resolve either the entering or the exiting end for the slot's path type.
    pub(crate) fn portal_slot(
        &self,
        point: [f32; 4],
        object: u64,
        slot_type: u32,
        is_exit: bool,
    ) -> Result<[f32; 4], Unsupported> {
        if slot_type == 0 {
            return Ok(point);
        }
        let Some(lot) = self.slot_lot(object).and_then(|id| self.lot(id)) else {
            return Ok(point);
        };
        let portals = self
            .lot_portals(lot.id, Some(slot_type))
            .ok_or(Unsupported)?
            .lot;
        let list = &portals.connectivity.portal_list;
        let owned = list.iter().filter(|portal| portal.owner == object);
        let owned = owned.map(|portal| Cow::Borrowed(&**portal));
        snap(
            lot,
            &portals.local_to_world,
            owned,
            point,
            slot_type,
            is_exit,
        )
    }

    /// [`Self::portal_slot`] for the portals of `current`, the object's lot.
    #[cfg(native_stubs)]
    pub(crate) fn current_portal_slot(
        &self,
        current: &CurrentLot<'_>,
        point: [f32; 4],
        object: u64,
        slot_type: u32,
        is_exit: bool,
    ) -> Result<[f32; 4], Unsupported> {
        let Some(lot) = self.slot_lot(object).and_then(|id| self.lot(id)) else {
            return Ok(point);
        };
        let owned = current.portals_of(object);
        snap(
            lot,
            current.local_to_world,
            owned,
            point,
            slot_type,
            is_exit,
        )
    }

    /// Read the OBJD words needed by route queries.
    pub(crate) fn catalog(&self, object: u64) -> Result<Option<objd::Routing>, Unsupported> {
        let Some(key) = self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
            .and_then(|state| state.catalog)
            .filter(|key| key.type_id == oh_formats::types::OBJD)
        else {
            return Ok(None);
        };
        // A mounted reader keeps them for all of its searches.
        #[cfg(native_stubs)]
        let catalogs = self
            .reader
            .map_or(&self.slots.catalogs, |reader| &reader.resources().catalogs);
        #[cfg(not(native_stubs))]
        let catalogs = &self.slots.catalogs;
        let mut catalogs = catalogs.borrow_mut();
        let catalog = match catalogs.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            #[cfg(native_stubs)]
            Entry::Vacant(entry) => {
                let bytes =
                    crate::object_factory::saved_or_catalog(key).map_err(|_| Unsupported)?;
                entry.insert(
                    bytes
                        .as_deref()
                        .map(objd::routing)
                        .transpose()
                        .map_err(|_| Unsupported)?,
                )
            }
            #[cfg(not(native_stubs))]
            Entry::Vacant(_) => return Err(Unsupported),
        };
        Ok(*catalog)
    }

    /// The first routing row of this name. The ordinary goal lookup checks
    /// availability separately. The alternate segment endpoint also uses disabled rows.
    pub(super) fn routing_slot(
        &self,
        object: u64,
        name: u32,
    ) -> Result<Option<Matrix>, Unsupported> {
        self.with_routing_rows(object, |rows| {
            Ok(rows
                .iter()
                .find(|slot| slot.name_hash == name)
                .map(local_matrix))
        })
    }

    /// Look up the cached routing rows once, including for multi-slot bridges.
    pub(super) fn with_routing_rows<T>(
        &self,
        object: u64,
        read: impl FnOnce(&[StaticSlot]) -> Result<Option<T>, Unsupported>,
    ) -> Result<Option<T>, Unsupported> {
        let Some(key) = self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
            .and_then(|state| state.slot_resource)
        else {
            #[cfg(native_stubs)]
            {
                let rows = self.built_slots(object)?;
                if !rows.is_empty() {
                    return read(&rows);
                }
            }
            return Ok(None);
        };
        let mut tables = self.slots.tables.borrow_mut();
        let rows = match tables.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            #[cfg(native_stubs)]
            Entry::Vacant(entry) => {
                let rows = crate::slots::find_slot_resource(key, |bytes| {
                    Ok(oh_formats::lot::parse_routing_slots(bytes)?)
                })
                .map_err(|_| Unsupported)?;
                entry.insert(rows.unwrap_or_default())
            }
            #[cfg(not(native_stubs))]
            Entry::Vacant(_) => return Err(Unsupported),
        };
        read(rows)
    }
}

/// Move a slot to the end of the first of its owner's portals that it
/// stands at.
fn snap<'a>(
    lot: &LotView,
    local_to_world: &[f32; 16],
    portals: impl Iterator<Item = Cow<'a, PortalObject>>,
    point: [f32; 4],
    slot_type: u32,
    is_exit: bool,
) -> Result<[f32; 4], Unsupported> {
    let mut portals = portals.peekable();
    if portals.peek().is_none() {
        return Ok(point);
    }
    let [x, y, z, w] = point;
    let local = lot.local([x, y, z]);
    let level = lot.floor_level(local)?;
    let world = |end: NodePoint| lot_to_world(local_to_world, end.x, end.z);
    let matches = |a: f32, b: f32| (a - b).abs() < 0.005;
    let aligned = |end: NodePoint| {
        let [ex, ez] = world(end);
        end.level == level && matches(x, ex) && matches(z, ez)
    };
    let Some(portal) =
        portals.find(|p| aligned(p.ends[0]) || (!p.shared_ends() && aligned(p.ends[1])))
    else {
        return Ok(point);
    };
    let first = portal.ends[0];
    let side = first.level == level && matches(local.x, first.x) && matches(local.z, first.z);
    let [x, z] = world(portal.end(Some(slot_type), side, is_exit));
    Ok([x, y, z, w])
}

pub(crate) fn local_matrix(slot: &StaticSlot) -> Matrix {
    let [x, y, z] = slot.matrix;
    let rows: Matrix = std::array::from_fn(|i| [x[i], y[i], z[i], f32::from(i == 3)]);
    let Some([tx, ty, tz, rx, ry, rz]) = slot.offset else {
        return rows;
    };
    // Rotate row vectors about X, Y and Z, then translate in object space.
    let [(sx, cx), (sy, cy), (sz, cz)] = [rx, ry, rz].map(|angle| {
        let (sin, cos) = f64::from(angle).sin_cos();
        (sin as f32, cos as f32)
    });
    let adjustment = [
        [cz * cy, sz * cy, -sy, 0.0],
        [cz * sx * sy - sz * cx, sz * sx * sy + cz * cx, cy * sx, 0.0],
        [cz * cx * sy + sz * sx, sz * cx * sy - cz * sx, cy * cx, 0.0],
        [tx, ty, tz, 1.0],
    ];
    rows.map(|row| transform_row(row, &adjustment))
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use oh_world::native_objects::NativeObjects;

    use super::super::{world::tests::object, world_lot::tests::lot_package, SearchWorld};
    use super::*;

    const KEY: Tgi = Tgi {
        type_id: oh_formats::lot::RSLT_TYPE,
        group: 1,
        instance: 2,
    };
    const SLOT: StaticSlot = StaticSlot {
        name_hash: 5,
        bone_hash: 9,
        flags: None,
        matrix: [
            [0.0, 0.0, 1.0, 2.0],
            [0.0, 1.0, 0.0, 3.0],
            [-1.0, 0.0, 0.0, 4.0],
        ],
        offset: None,
    };

    #[test]
    fn slot_axes_and_translation_include_the_authored_adjustment() {
        assert_eq!(
            local_matrix(&SLOT),
            [
                [0.0, 0.0, -1.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
                [2.0, 3.0, 4.0, 1.0],
            ]
        );
        let adjusted = StaticSlot {
            offset: Some([10.0, 20.0, 30.0, FRAC_PI_2, FRAC_PI_2, -FRAC_PI_2]),
            ..SLOT
        };
        // (x,y,z) -> (x,-z,y) -> (y,-z,-x) -> (-z,-y,-x).
        let expected = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, -1.0, 0.0, 0.0],
            [0.0, 0.0, -1.0, 0.0],
            [6.0, 17.0, 28.0, 1.0],
        ];
        for (row, expected) in local_matrix(&adjusted).iter().zip(expected) {
            for (lane, expected) in row.iter().zip(expected) {
                assert!((lane - expected).abs() < 1e-6, "{row:?}");
            }
        }
    }

    #[test]
    fn slot_snap_uses_the_owners_location_and_does_not_hide_unreadable_lots() {
        let mut located = object(24, [0.0, 5.0, 0.0], Some(0));
        located.group = 0x77;
        let mut absent = object(25, [0.0, 5.0, 0.0], None);
        absent.group = 0x77;
        let objects = NativeObjects::from_saved([located, absent]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| None).unwrap();
        let point = [1.0, 5.3, 1.0, 1.0];
        assert_eq!(world.snap_slot_point(point, 24, 0), Ok(point));
        assert_eq!(world.snap_slot_point(point, 25, 0x101), Ok(point));
        assert_eq!(world.snap_slot_point(point, 26, 0x101), Ok(point));
        assert_eq!(world.snap_slot_point(point, 24, 0x101), Err(Unsupported));
    }

    #[test]
    fn slot_snap_matches_owner_level_and_side_before_selecting_a_variant() {
        use super::super::planner::portal_cost::{PortalObject, PortalVariant};
        use super::super::world_portals::LotPortals;

        let mut owner = object(24, [0.0, 5.0, 0.0], Some(0));
        owner.group = 0x77;
        let objects = NativeObjects::from_saved([owner]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let mut world =
            SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| None).unwrap();
        let mut portals = LotPortals {
            local_to_world: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 5.0, 0.0, 1.0,
            ],
            ..Default::default()
        };
        let end = |x, z| NodePoint { x, z, level: 0 };
        let make = |owner, flags, shift| PortalObject {
            owner,
            flags,
            ends: [end(0.0, 0.0), end(1.0, 1.0)],
            permissions: 2,
            variants: vec![PortalVariant {
                mask: 1 | 0x108,
                points: [
                    end(shift, 0.5),
                    end(2.0, 1.0),
                    end(1.5, shift),
                    end(1.0, 2.0),
                ],
            }],
            ..Default::default()
        };
        portals.connectivity_mut().portal_list = vec![
            make(23, 0, 0.1).into(),
            make(24, 2, 0.2).into(),
            make(24, 0, 0.3).into(),
            make(24, 0, 0.4).into(),
        ];
        world.portals = vec![(0x77, portals)].into();
        let snap = |x, y, z, ty| world.snap_slot_point([x, y, z, 17.0], 24, ty).unwrap();
        assert_eq!(snap(0.004, 5.2, 0.004, 0x101), [0.2, 5.2, 0.5, 17.0]);
        assert_eq!(snap(1.0, 5.7, 1.0, 0x101), [1.5, 5.7, 0.3, 17.0]);
        assert_eq!(snap(0.005, 5.2, 0.0, 0x101), [0.005, 5.2, 0.0, 17.0]);
        assert_eq!(snap(0.0, 5.2, 0.005, 0x101), [0.0, 5.2, 0.005, 17.0]);
        assert_eq!(snap(1.0, 8.1, 1.0, 0x101), [1.0, 8.1, 1.0, 17.0]);
        assert_eq!(snap(1.001, 5.0, 1.0, 0x102), [1.0, 5.0, 1.0, 17.0]);
        assert_eq!(snap(1.001, 5.0, 1.0, 0), [1.001, 5.0, 1.0, 17.0]);
        let endpoint = |x, z, exit| {
            world
                .portal_slot([x, 5.2, z, 17.0], 24, 0x2108, exit)
                .unwrap()
        };
        assert_eq!(endpoint(0.0, 0.0, false), [0.2, 5.2, 0.5, 17.0]);
        assert_eq!(endpoint(0.0, 0.0, true), [1.0, 5.2, 2.0, 17.0]);
        assert_eq!(endpoint(1.0, 1.0, false), [1.5, 5.2, 0.3, 17.0]);
        assert_eq!(endpoint(1.0, 1.0, true), [2.0, 5.2, 1.0, 17.0]);
    }

    #[test]
    fn slot_lookup_distinguishes_component_table_row_and_enabled_flag() {
        let placed = |guid| object(guid, [0.0; 3], None);
        let mut empty = placed(2);
        empty.spatial.slots = true;
        let mut active = placed(3);
        active.slot_resource = Some(KEY);
        let catalog = Tgi {
            type_id: oh_formats::types::OBJD,
            ..KEY
        };
        active.catalog = Some(catalog);
        let mut disabled = placed(4);
        disabled.slot_resource = Some(KEY);
        disabled.catalog = Some(KEY); // A non-OBJD key has no route properties.
        let mut objects = NativeObjects::from_saved([placed(1), empty, active, disabled]).unwrap();
        objects.set_slot_enabled(4, 5, false);

        let package = lot_package(0.0, [0, 0]);
        let world = SavedSearchWorld::new(&objects, &package, [], None, &|_, _| None).unwrap();
        let other = StaticSlot {
            offset: Some([1.0; 6]),
            ..SLOT
        };
        world
            .slots
            .tables
            .borrow_mut()
            .insert(KEY, vec![SLOT, other]);
        let entry = objd::Routing {
            build_categories: 0x10000,
            ..Default::default()
        };
        world
            .slots
            .catalogs
            .borrow_mut()
            .insert(catalog, Some(entry));
        assert_eq!(world.catalog(3), Ok(Some(entry)));
        assert_eq!(world.catalog(4), Ok(None));

        assert_eq!(world.has_slots(1), Ok(false));
        assert_eq!(world.has_slots(2), Ok(true));
        assert_eq!(world.has_slots(3), Ok(true));
        assert_eq!(world.slot_matrix(2, 5), Ok(None));
        assert_eq!(world.slot_matrix(3, 1), Ok(None));
        assert_eq!(world.slot_matrix(3, 5), Ok(Some(local_matrix(&SLOT))));
        assert_eq!(world.slot_matrix(4, 5), Ok(None));
        assert_eq!(world.routing_slot(4, 5), Ok(Some(local_matrix(&SLOT))));
    }
}
