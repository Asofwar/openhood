//! Routing slots of modular stairs.
//!
//! No package holds a slot table for these objects. Build/Buy makes a pair of
//! slots for each unit of the flight's width, and the scripts count the pairs
//! to find a free lane.

use oh_formats::lot::{ModularStairPlacement, StaticSlot};

use super::SavedSearchWorld;
use crate::{
    route_plan::Unsupported, route_search::world_lot::LotView,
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
    let point = |x, z, level| Ok([x, view.stair_floor([x, z], level)?, z]);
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
    pub(super) fn stair_slots(&self, object: u64) -> Result<Vec<StaticSlot>, Unsupported> {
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
pub(super) mod tests {
    use super::super::super::{
        world::tests::object,
        world_lot::{tests::lot_package, LotPoint},
    };
    use super::*;
    use crate::route_search::world_slots::local_matrix;
    use crate::saved_native_reader::world_facing_rotation;
    use oh_formats::{lot::ModularStairPoint, lot_routing::PortalEndpoint};
    use oh_world::native_objects::{NativeObjectState, NativeObjects, NativeTransform};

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

    /// `lot_package` turned by `heading`.
    pub(in super::super) fn turned_package(heading: f32) -> oh_dbpf::Package {
        let package = lot_package(0., [0; 2]);
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi.type_id == oh_formats::types::LDES)
            .unwrap();
        let mut ldes = package.read(entry).unwrap().into_owned();
        // The heading follows the version, 36 bytes of header and the origin.
        ldes[50..54].copy_from_slice(&heading.to_le_bytes());
        package.with_overlay(vec![(entry.tgi, Some(ldes))]).unwrap()
    }

    /// One flight two lanes wide and three quarters of a tile long, each way.
    fn flights() -> [ModularStairPlacement; 4] {
        [
            (0, [0.5, 2.], [1.25, 0.]),
            (2, [2., 1.5], [0., 0.75]),
            (4, [1.5, 0.], [0.75, 2.]),
            (6, [0., 0.5], [2., 1.25]),
        ]
        .map(|(orientation, from, to)| ModularStairPlacement {
            id: 1,
            owner: 24,
            orientation,
            from: ModularStairPoint {
                x: from[0],
                z: from[1],
                level: 1,
            },
            to: ModularStairPoint {
                x: to[0],
                z: to[1],
                level: 0,
            },
            state: None,
        })
    }

    /// The same flights moved along their run until they end at the lot's edge.
    fn flights_to_the_edge() -> [ModularStairPlacement; 4] {
        let mut flights = flights();
        for (stair, [x, z]) in
            flights
                .iter_mut()
                .zip([[0.75, 0.], [0., -0.75], [-0.75, 0.], [0., 0.75]])
        {
            for point in [&mut stair.from, &mut stair.to] {
                point.x += x;
                point.z += z;
            }
        }
        flights
    }

    fn near(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    #[test]
    fn a_flight_to_the_edge_of_the_lot_keeps_the_height_of_the_edge() {
        let package = turned_package(0.6);
        let view = LotView::read(&package, 0x77).unwrap();
        for stair in flights_to_the_edge() {
            let start = SavedWorldRouting::stair_lanes(&stair).unwrap()[0].start;
            assert!(!view.contains(LotPoint {
                x: start.x,
                y: 0.,
                z: start.z
            }));
            // The lower floor is at 5 m and the upper one at 8 m.
            for slot in rows(&view, &stair).unwrap() {
                let top = (0..2).any(|lane| slot.name_hash == name_hash("Top", lane));
                let height = slot.matrix[1][3];
                assert_eq!(height, if top { 3. } else { 0. }, "{}", stair.orientation);
            }
            let (saved, mut wrong) = saved_at_the_corner(&package, &view, &stair);
            assert_eq!(SavedWorldRouting::settle_stairs(&saved, &mut wrong), 1);
            let settled = wrong[0].transform.unwrap().position;
            assert!(
                near(settled, pose_of(&view, &stair).position),
                "{settled:?}"
            );
        }
    }

    /// The lot with one flight, and its object left at the top corner.
    fn saved_at_the_corner(
        package: &oh_dbpf::Package,
        view: &LotView,
        stair: &ModularStairPlacement,
    ) -> (oh_dbpf::Package, [NativeObjectState; 1]) {
        let mut bytes: Vec<u8> = [6_u32, 1, stair.id]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        bytes.extend([0; 8]);
        bytes.extend(stair.owner.to_le_bytes());
        bytes.extend(stair.orientation.to_le_bytes());
        for point in [stair.from, stair.to] {
            bytes.extend(point.x.to_le_bytes());
            bytes.extend(point.z.to_le_bytes());
            bytes.extend(point.level.to_le_bytes());
        }
        bytes.extend([0; 8]);
        let key = oh_dbpf::Tgi {
            type_id: oh_formats::lot::MODULAR_STAIRS_TYPE,
            group: 0,
            instance: 0x77,
        };
        let [x, z] = view.world_xz([stair.from.x, stair.from.z]);
        (
            package.with_overlay(vec![(key, Some(bytes))]).unwrap(),
            [stair_object([x, 8., z], 1)],
        )
    }

    fn stair_object(position: [f32; 3], level: i32) -> NativeObjectState {
        let mut state = object(24, position, Some(level));
        state.group = 0x77;
        state
    }

    /// Check a flight's slots in the world, given the pose of its object.
    fn assert_slots_at_portals(
        view: &LotView,
        stair: &ModularStairPlacement,
        pose: NativeTransform,
        tolerance: f32,
    ) {
        let slots = rows(view, stair).unwrap();
        let lanes = SavedWorldRouting::stair_lanes(stair).unwrap();
        assert_eq!(slots.len(), lanes.len() * 2);
        for (lane, portal) in lanes.iter().enumerate() {
            let world = |end: PortalEndpoint| {
                let point = LotPoint {
                    x: end.x,
                    y: 0.,
                    z: end.z,
                };
                let y = view.routing_floor(point, end.level, true).unwrap();
                let [x, z] = view.world_xz([end.x, end.z]);
                [x, y, z]
            };
            let ends = [world(portal.end), world(portal.start)];
            for (i, end) in ["Top", "Bottom"].into_iter().enumerate() {
                let name = name_hash(end, lane);
                let slot = slots.iter().find(|slot| slot.name_hash == name).unwrap();
                let [x, y, z] = slot.matrix;
                let at = |offset: [f32; 3]| {
                    let child = NativeTransform {
                        position: offset,
                        rotation: [0., 0., 0., 1.],
                        parent: None,
                    };
                    pose.compose_child(child).position
                };
                let place = at([x[3], y[3], z[3]]);
                let ahead = at([x[3] + x[2], y[3] + y[2], z[3] + z[2]]);
                let near = |a: [f32; 3], b: [f32; 3]| {
                    a.iter().zip(b).all(|(a, b)| (a - b).abs() < tolerance)
                };
                assert!(
                    near(place, ends[i]),
                    "{:016X} {} {end}{lane} {place:?} {:?}",
                    stair.owner,
                    stair.orientation,
                    ends[i]
                );
                // The slot looks along the flight, at the other slot.
                let other = ends[1 - i];
                let run = (other[0] - place[0]).hypot(other[2] - place[2]);
                let toward = [
                    place[0] + (other[0] - place[0]) / run,
                    place[1],
                    place[2] + (other[2] - place[2]) / run,
                ];
                assert!(
                    near(ahead, toward),
                    "{:016X} {end}{lane} {ahead:?}",
                    stair.owner
                );
            }
        }
    }

    fn pose_of(view: &LotView, stair: &ModularStairPlacement) -> NativeTransform {
        let to_world = |[x, y, z]: [f32; 3]| {
            let [x, z] = view.world_xz([x, z]);
            [x, y, z]
        };
        let (position, facing) = SavedWorldRouting::stair_pose(stair, 5., to_world).unwrap();
        NativeTransform {
            position,
            rotation: world_facing_rotation(facing).unwrap(),
            parent: None,
        }
    }

    #[test]
    fn a_built_flight_has_its_slots_at_the_portals_whichever_way_it_runs() {
        for heading in [0., 0.6, -2.] {
            let view = LotView::read(&turned_package(heading), 0x77).unwrap();
            for stair in flights() {
                assert_slots_at_portals(&view, &stair, pose_of(&view, &stair), 1e-4);
            }
        }
    }

    #[test]
    fn only_a_flight_left_at_its_top_corner_is_moved_when_a_save_opens() {
        let package = turned_package(0.6);
        let view = LotView::read(&package, 0x77).unwrap();
        for stair in flights() {
            let [x, z] = view.world_xz([stair.from.x, stair.from.z]);
            let right = pose_of(&view, &stair);
            let (package, mut wrong) = saved_at_the_corner(&package, &view, &stair);
            assert_eq!(SavedWorldRouting::settle_stairs(&package, &mut wrong), 1);
            let settled = wrong[0].transform.unwrap();
            assert!(near(settled.position, right.position));
            assert_slots_at_portals(&view, &stair, settled, 1e-4);
            assert_eq!(wrong[0].location.unwrap().level, 0);
            let mut kept = [
                stair_object(right.position, 0),
                stair_object([x + 0.1, 8., z], 1),
                stair_object([x, 7., z], 1),
            ];
            let before = kept.clone();
            assert_eq!(SavedWorldRouting::settle_stairs(&package, &mut kept), 0);
            assert_eq!(kept, before);
        }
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
                let transform = state.transform.as_ref().context("missing pose")?;
                let pose = NativeTransform {
                    position: transform.position,
                    rotation: transform.rotation,
                    parent: None,
                };
                assert_slots_at_portals(view, &stair, pose, 0.01);
                let location = state.location.context("missing location")?;
                assert_eq!(location.level, lane.level, "{owner:016X}");
                assert!((location.x - lane.x).abs() < 0.01 && (location.z - lane.z).abs() < 0.01);
                checked += 1;
            }
        }
        assert_eq!(checked, 188);
        Ok(())
    }
}
