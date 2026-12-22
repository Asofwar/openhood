//! Routing slots of platforms and pools.
//!
//! No package holds a slot table for these objects. Build/Buy makes a pair of
//! slots at each open side of the area and a portal between them, so a saved
//! portal gives the place of its pair. The scripts count the pairs to find a
//! free lane. Around each slot lies a placement area of the same name, which
//! the scripts enable while a Sim is on the lane.

use oh_formats::{footprint::Area, lot::StaticSlot, lot_routing::PortalCost};
use oh_world::native_objects::NativeWorldPose;

use super::SavedSearchWorld;
use crate::{
    route_plan::Unsupported,
    route_search::world_lot::{LotPoint, LotView},
};

/// How the pair stands at the side: distances from it and the height of the
/// inner slot over the floor there.
#[derive(Clone, Copy)]
struct Pair {
    prefix: &'static str,
    outside: f32,
    inside: f32,
    raise: f32,
    /// Floor of the outer area over that of the owner.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    outside_level: i8,
}

const PLATFORM: Pair = Pair {
    prefix: "RoutingSlot_Platform",
    outside: 0.22,
    inside: 0.18,
    raise: 0.1875,
    outside_level: 0,
};
const POOL: Pair = Pair {
    prefix: "RoutingSlot_Pool",
    outside: 0.229,
    inside: 0.746,
    raise: -0.25,
    outside_level: 1,
};

impl Pair {
    /// The two slots of a portal in the frame of the owner. Both face the side.
    fn slots(
        &self,
        view: &LotView,
        pose: &NativeWorldPose,
        lane: usize,
        portal: &PortalCost,
    ) -> Result<[StaticSlot; 2], Unsupported> {
        let (from, to) = (portal.start, portal.end);
        let [dx, dz] = [to.x - from.x, to.z - from.z];
        let run = dx.hypot(dz);
        if !run.is_finite() || run <= 0. {
            return Err(Unsupported);
        }
        let part = self.outside / (self.outside + self.inside);
        let side = LotPoint {
            x: from.x + dx * part,
            y: 0.,
            z: from.z + dz * part,
        };
        let floor = view.edge_floor([side.x, side.z], from.level)?;
        let slot = |side: &str, end: [f32; 2], height: f32, sign: f32| {
            let [x, z] = view.world_xz(end);
            let [ahead_x, ahead_z] =
                view.world_xz([end[0] + sign * dx / run, end[1] + sign * dz / run]);
            let offset = [
                x - pose.position[0],
                floor + height - pose.position[1],
                z - pose.position[2],
            ];
            let (right, forward) = (pose.x_axis(), pose.z_axis());
            let along = |axis: [f32; 3], v: [f32; 3]| axis.iter().zip(v).map(|(a, b)| a * b).sum();
            let ahead = [ahead_x - x, 0., ahead_z - z];
            let (sin, cos): (f32, f32) = (along(right, ahead), along(forward, ahead));
            StaticSlot {
                name_hash: crate::object_factory::override_id(&format!(
                    "{}_{side}{lane}",
                    self.prefix
                )),
                bone_hash: 0,
                flags: None,
                matrix: [
                    [cos, 0., sin, along(right, offset)],
                    [0., 1., 0., along(pose.up, offset)],
                    [-sin, 0., cos, along(forward, offset)],
                ],
                offset: None,
            }
        };
        Ok([
            slot("Outside", [from.x, from.z], 0., 1.),
            slot("Inside", [to.x, to.z], self.raise, -1.),
        ])
    }
}

impl SavedSearchWorld<'_> {
    /// How the pairs of a platform or a pool stand; `None` for any other
    /// object.
    fn edge_pair(&self, lot: u64, object: u64) -> Result<Option<Pair>, Unsupported> {
        Ok(if self.is_platform_owner(lot, object)? {
            Some(PLATFORM)
        } else if self.is_pool_owner(lot, object)? {
            Some(POOL)
        } else {
            None
        })
    }

    /// Whether the engine builds lanes on the sides of the object. A save
    /// may keep one of their areas enabled, but the original builds them
    /// anew when it loads the lot, all disabled.
    #[cfg(native_stubs)]
    pub(crate) fn has_lanes(&self, object: u64) -> Result<bool, Unsupported> {
        let lot = self.slot_lot(object).ok_or(Unsupported)?;
        Ok(self.edge_pair(lot, object)?.is_some())
    }

    /// The pairs of slots of a platform or a pool; empty for any other object.
    fn edge_slots(&self, object: u64) -> Result<Vec<(Pair, [StaticSlot; 2])>, Unsupported> {
        let Some((lot, routing)) = self.slot_lot(object).zip(self.routing) else {
            return Ok(Vec::new());
        };
        let mut portals = routing.portals_for_owner(lot, object).peekable();
        if portals.peek().is_none() {
            return Ok(Vec::new());
        }
        let Some(pair) = self.edge_pair(lot, object)? else {
            return Ok(Vec::new());
        };
        let view = self.lot(lot).ok_or(Unsupported)?;
        let pose = self.objects.transform_pose(object).ok_or(Unsupported)?;
        let mut slots = Vec::new();
        for (lane, portal) in portals.enumerate() {
            slots.push((pair, pair.slots(view, &pose, lane, portal)?));
        }
        Ok(slots)
    }

    /// The routing slots the engine makes for an object without a slot table.
    pub(crate) fn built_slots(&self, object: u64) -> Result<Vec<StaticSlot>, Unsupported> {
        let slots = self.stair_slots(object)?;
        if slots.is_empty() {
            let pairs = self.edge_slots(object)?;
            Ok(pairs.into_iter().flat_map(|(_, pair)| pair).collect())
        } else {
            Ok(slots)
        }
    }

    /// The placement areas around the slots of a platform or a pool, outer
    /// and inner in turn: squares of one metre along the axes of the owner,
    /// disabled as the engine makes them. `None` for any other object.
    #[cfg(native_stubs)]
    pub(crate) fn lane_areas(&self, object: u64) -> Result<Option<Vec<Area>>, Unsupported> {
        if !self.has_lanes(object)? {
            return Ok(None);
        }
        const HALF: f32 = 0.5;
        let area = |slot: &StaticSlot, level_offset| {
            let [x, z] = [slot.matrix[0][3], slot.matrix[2][3]];
            let bounds = [x - HALF, z - HALF, x + HALF, z + HALF];
            let [left, near, right, far] = bounds;
            Area {
                name: slot.name_hash,
                priority: 0,
                flags: 1,
                points: vec![[right, far], [right, near], [left, near], [left, far]],
                intersection: 8,
                surface_type: 0,
                extra_mask: None,
                surface_attributes: 0,
                level_offset,
                height: None,
                bounds,
            }
        };
        let pairs = self.edge_slots(object)?;
        let areas = pairs
            .iter()
            .flat_map(|(pair, [outside, inside])| {
                [area(outside, pair.outside_level), area(inside, 0)]
            })
            .collect();
        Ok(Some(areas))
    }
}

#[cfg(test)]
mod tests {
    use oh_dbpf::Tgi;
    use oh_formats::{lot::managers, lot_routing::PortalEndpoint};
    use oh_world::native_objects::NativeObjects;

    use super::super::super::world::tests::object;
    use super::super::stairs::tests::turned_package;
    use super::*;

    const LOT: u64 = 0x77;

    /// A list with one area.
    fn list(version: u32, owner: u64) -> Vec<u8> {
        let mut bytes = [version, 1].map(u32::to_le_bytes).concat();
        bytes.extend([0; 6]);
        bytes.extend(owner.to_le_bytes());
        bytes
    }

    #[test]
    fn a_side_has_a_slot_at_each_end_of_its_portal_facing_the_side() {
        let lists = [
            (managers::PLATFORMS_TYPE, list(1, 24), PLATFORM),
            (managers::POOLS_TYPE, list(7, 24), POOL),
        ];
        for (type_id, list, pair) in lists {
            let key = Tgi {
                type_id,
                group: 0,
                instance: LOT,
            };
            let package = turned_package(0.6)
                .with_overlay(vec![(key, Some(list))])
                .unwrap();
            // The owner is turned on its own as well.
            let mut owner = object(24, [1.5, 5.5, 1.], Some(0));
            owner.group = LOT;
            let (sin, cos) = 0.4_f32.sin_cos();
            owner.transform.as_mut().unwrap().rotation = [0., sin, 0., cos];
            let mut other = object(25, [0.5, 5., 0.5], Some(0));
            other.group = LOT;
            let objects = NativeObjects::from_saved([owner, other]).unwrap();
            let mut routing = crate::saved_world_routing::routing_fixture(0, false);
            // The sides are at X = 1 and at Z = 1.
            let end = |x, z| PortalEndpoint { x, z, level: 0 };
            let sides = [
                [end(1. - pair.outside, 0.5), end(1. + pair.inside, 0.5)],
                [end(1.5, 1. + pair.outside), end(1.5, 1. - pair.inside)],
            ];
            for owner in [24, 25] {
                for [start, end] in sides {
                    let cost = 6.;
                    assert!(routing.add_portal(
                        LOT,
                        PortalCost {
                            owner,
                            start,
                            end,
                            cost
                        }
                    ));
                }
            }
            let mut world =
                SavedSearchWorld::new(&objects, &package, [LOT], Some(3.), &|_, _| None).unwrap();
            world.routing = Some(&routing);
            assert_eq!(world.built_slots(24).unwrap().len(), 4);
            assert!(world.built_slots(25).unwrap().is_empty());
            let view = world.lot(LOT).unwrap();
            let pose = objects.world_pose(24).unwrap();
            for (lane, ends) in sides.into_iter().enumerate() {
                for (i, side) in ["Outside", "Inside"].into_iter().enumerate() {
                    let name = format!("{}_{side}{lane}", pair.prefix);
                    let name = crate::object_factory::override_id(&name);
                    let slot = world.routing_slot(24, name).unwrap().unwrap();
                    let [x, y, z, _] = slot[3];
                    let at = pose.transform_point([x, y, z]);
                    let ahead =
                        pose.transform_point([x + slot[2][0], y + slot[2][1], z + slot[2][2]]);
                    let (from, to) = (ends[i], ends[1 - i]);
                    let run = (to.x - from.x).hypot(to.z - from.z);
                    let next = [
                        from.x + (to.x - from.x) / run,
                        from.z + (to.z - from.z) / run,
                    ];
                    let height = 5. + if i == 0 { 0. } else { pair.raise };
                    for (point, xz) in [(at, [from.x, from.z]), (ahead, next)] {
                        let [x, z] = view.world_xz(xz);
                        let expected = [x, height, z];
                        assert!(
                            point
                                .iter()
                                .zip(expected)
                                .all(|(a, b)| (a - b).abs() < 1e-4),
                            "{side}{lane} {point:?} {expected:?}"
                        );
                    }
                }
            }
        }
    }
}
