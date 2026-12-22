//! Routing slots of modular stairs.
//!
//! No package holds a slot table for these objects. Build/Buy makes a pair of
//! slots for each unit of the flight's width, and the scripts count the pairs
//! to find a free lane.

use oh_formats::lot::{ModularStairPlacement, StaticSlot};

use super::SavedSearchWorld;
use crate::{
    route_plan::Unsupported,
    route_search::world_lot::{LotPoint, LotView},
    saved_world_routing::SavedWorldRouting,
};

const OCTANT: f32 = std::f32::consts::FRAC_PI_4;

/// Script hash of a lane's slot name.
fn name_hash(end: &str, lane: usize) -> u32 {
    crate::object_factory::override_id(&format!("RoutingSlot_Stairs_{end}{lane}"))
}

/// The slots of a flight in the local frame of its object, which stands in
/// the first bottom slot and is turned with the lot.
fn rows(view: &LotView, stair: &ModularStairPlacement) -> Result<Vec<StaticSlot>, Unsupported> {
    let lanes = SavedWorldRouting::stair_lanes(stair).ok_or(Unsupported)?;
    let point = |x, z, level| {
        let y = view.routing_floor(LotPoint { x, y: 0., z }, level, true)?;
        Ok([x, y, z])
    };
    let mut origin = None;
    let mut slots = Vec::with_capacity(lanes.len() * 2);
    for (lane, portal) in lanes.iter().enumerate() {
        let top = point(portal.end.x, portal.end.z, portal.end.level)?;
        let bottom = point(portal.start.x, portal.start.z, portal.start.level)?;
        let origin = *origin.get_or_insert(bottom);
        // Both slots face the flight.
        for (end, at, turn) in [("Top", top, 2), ("Bottom", bottom, 6)] {
            let (sin, cos) = (((stair.orientation + turn) % 8) as f32 * OCTANT).sin_cos();
            let [x, y, z]: [f32; 3] = std::array::from_fn(|axis| at[axis] - origin[axis]);
            slots.push(StaticSlot {
                name_hash: name_hash(end, lane),
                bone_hash: 0,
                flags: None,
                matrix: [[cos, 0., sin, x], [0., 1., 0., y], [-sin, 0., cos, z]],
                offset: None,
            });
        }
    }
    Ok(slots)
}

impl SavedSearchWorld<'_> {
    /// The routing slots of a modular stair; empty for any other object.
    pub(crate) fn stair_slots(&self, object: u64) -> Result<Vec<StaticSlot>, Unsupported> {
        let Some((lot, stair)) = self.slot_lot(object).and_then(|lot| {
            let stair = self.routing?.modular_stair(lot, object)?;
            Some((lot, stair))
        }) else {
            return Ok(Vec::new());
        };
        rows(self.lot(lot).ok_or(Unsupported)?, stair)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{world::tests::object, world_lot::tests::lot_package};
    use super::*;
    use crate::route_search::world_slots::local_matrix;
    use oh_formats::lot::ModularStairPoint;
    use oh_world::native_objects::NativeObjects;

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5)
    }

    #[test]
    fn each_lane_of_a_flight_has_a_top_and_a_bottom_slot_facing_it() {
        // Script values of Stairs.RoutingSlots.
        assert_eq!(name_hash("Bottom", 0), 0xc6fb_8b48);
        assert_eq!(name_hash("Top", 0), 0x77c9_99b6);
        let mut owner = object(24, [1.876, 5.0, 1.5], Some(0));
        owner.group = 0x77;
        let mut other = object(25, [0.5, 5.0, 0.5], Some(0));
        other.group = 0x77;
        let objects = NativeObjects::from_saved([owner, other]).unwrap();
        let package = lot_package(0., [0; 2]);
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        let stair = ModularStairPlacement {
            id: 1,
            owner: 24,
            orientation: 0,
            from: ModularStairPoint {
                x: 0.5,
                z: 2.,
                level: 1,
            },
            to: ModularStairPoint {
                x: 1.25,
                z: 0.,
                level: 0,
            },
            state: None,
        };
        routing.edit_stair(0x77, stair, &[], true);
        let mut world =
            SavedSearchWorld::new(&objects, &package, [0x77], Some(3.), &|_, _| None).unwrap();
        assert_eq!(world.routing_slot(24, 0xc6fb_8b48), Ok(None));
        world.routing = Some(&routing);
        let slots = world.stair_slots(24).unwrap();
        assert_eq!(slots.len(), 4);
        let row = |end, lane| {
            let name = name_hash(end, lane);
            let slot = slots.iter().find(|slot| slot.name_hash == name).unwrap();
            let matrix = local_matrix(slot);
            assert_eq!(world.routing_slot(24, name), Ok(Some(matrix)));
            (matrix[2], matrix[3])
        };
        let (forward, at) = row("Bottom", 0);
        assert!(close(at, [0., 0., 0., 1.]), "{at:?}");
        assert!(close(forward, [-1., 0., 0., 0.]), "{forward:?}");
        let (forward, at) = row("Top", 0);
        assert!(close(at, [-1.582, 3., 0., 1.]), "{at:?}");
        assert!(close(forward, [1., 0., 0., 0.]), "{forward:?}");
        assert!(close(row("Bottom", 1).1, [0., 0., -1., 1.]));
        assert!(close(row("Top", 1).1, [-1.582, 3., -1., 1.]));
        assert!(world.stair_slots(25).unwrap().is_empty());
        assert_eq!(world.routing_slot(25, 0xc6fb_8b48), Ok(None));
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save"]
    fn every_saved_stair_stands_in_its_first_bottom_slot() -> anyhow::Result<()> {
        use anyhow::Context;
        use oh_formats::{lot, save_objects};
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = crate::save_slot::IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let package = slot.active_world();
        let saved = crate::saved_world_objects::parse(package, &graph)?;
        let mut checked = 0;
        for entry in package.entries() {
            if entry.tgi.type_id != lot::MODULAR_STAIRS_TYPE {
                continue;
            }
            let view = LotView::read(package, entry.tgi.instance);
            for stair in lot::parse_modular_stairs(&package.read(entry)?)? {
                let owner = stair.owner;
                let state = saved
                    .objects
                    .iter()
                    .find(|object| object.guid == owner)
                    .context("missing stair")?;
                assert_eq!(state.slots, None, "{owner:016X}");
                let view = view.as_ref().context("missing lot")?;
                let slots = rows(view, &stair).ok().context("stair slots")?;
                let lane = SavedWorldRouting::stair_lanes(&stair).context("lanes")?[0].start;
                let point = LotPoint {
                    x: lane.x,
                    y: 0.,
                    z: lane.z,
                };
                let y = view.routing_floor(point, lane.level, true).ok();
                let [x, z] = view.world_xz([lane.x, lane.z]);
                let at = state.transform.as_ref().context("missing pose")?.position;
                let expected = [x, y.context("floor")?, z];
                assert!(
                    at.iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.01),
                    "{owner:016X} {at:?} {expected:?}"
                );
                assert!(slots.len() >= 2);
                checked += 1;
            }
        }
        assert_eq!(checked, 188);
        Ok(())
    }
}
