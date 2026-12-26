//! Reconcile the slot pairs of restored modular stairs with their saved portals.

use std::collections::{HashMap, HashSet};

use oh_dbpf::Package;
use oh_formats::{
    lot::{parse_modular_stairs, ModularStairPlacement, MODULAR_STAIRS_TYPE},
    lot_routing::{PortalCost, PortalEndpoint},
};
use oh_world::native_objects::NativeObjectState;

use crate::{route_search::world_lot::LotView, saved_native_reader::world_facing_rotation};

pub(super) fn read(package: &Package) -> HashMap<(u64, u64), ModularStairPlacement> {
    read_lots(package, |_| true)
}

pub(super) fn read_lots(
    package: &Package,
    wanted: impl Fn(u64) -> bool,
) -> HashMap<(u64, u64), ModularStairPlacement> {
    let mut stairs = HashMap::new();
    let mut seen = HashSet::new();
    for entry in package
        .entries()
        .iter()
        .filter(|e| e.tgi.type_id == MODULAR_STAIRS_TYPE && e.tgi.group == 0)
        .filter(|e| wanted(e.tgi.instance))
    {
        let lot = entry.tgi.instance;
        if !seen.insert(lot) {
            stairs.retain(|&(group, _), _| group != lot);
            continue;
        }
        let placements = package
            .read(entry)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| Ok(parse_modular_stairs(&bytes)?));
        match placements {
            Ok(placements) => {
                for stair in placements {
                    if stairs.insert((lot, stair.owner), stair).is_some() {
                        stairs.retain(|&(group, _), _| group != lot);
                        break;
                    }
                }
            }
            Err(error) => eprintln!(
                "Saved lot {} modular stairs unavailable: {error:#}",
                entry.tgi
            ),
        }
    }
    stairs
}

/// The native operation returns zero if each generated pair matches an existing
/// portal and there are no unused portals to remove.
pub(super) fn unchanged<'a>(
    stair: &ModularStairPlacement,
    portals: impl Iterator<Item = &'a PortalCost>,
) -> bool {
    let mut existing: Vec<_> = portals.collect();
    let Some(generated) = lanes(stair) else {
        return false;
    };
    for PortalCost { start, end, .. } in generated {
        let Some(index) = existing
            .iter()
            .position(|portal| close(start, portal.start) && close(end, portal.end))
        else {
            return false;
        };
        existing.swap_remove(index);
    }
    existing.is_empty()
}

pub(super) fn lanes(stair: &ModularStairPlacement) -> Option<Vec<PortalCost>> {
    let from = stair.from;
    let to = stair.to;
    let (dx, dz, width) = match stair.orientation {
        0 => (0.0, -1.0, from.z - to.z),
        2 => (-1.0, 0.0, from.x - to.x),
        4 => (0.0, 1.0, to.z - from.z),
        6 => (1.0, 0.0, to.x - from.x),
        _ => return None,
    };
    if !(1. ..=64.).contains(&width) || width.fract() != 0.0 {
        return None;
    }
    let mut pairs = Vec::with_capacity(width as usize);
    for lane in 0..width as usize {
        let shift = lane as f32 + 0.5;
        let start = PortalEndpoint {
            x: (if dx == 0.0 { to.x } else { from.x }) - dz * 0.626 + dx * shift,
            z: (if dz == 0.0 { to.z } else { from.z }) + dx * 0.626 + dz * shift,
            level: to.level,
        };
        let end = PortalEndpoint {
            x: from.x + dz * 0.206 + dx * shift,
            z: from.z - dx * 0.206 + dz * shift,
            level: from.level,
        };
        pairs.push(PortalCost {
            owner: stair.owner,
            start,
            end,
            cost: 5.,
        });
    }
    Some(pairs)
}

/// World position and facing of a flight's object.
///
/// The object stands in the flight's first bottom slot and is turned only
/// with its lot, whichever way the flight runs. `floor` is the lot height of
/// that point and `to_world` the lot's transform.
pub(super) fn object_pose(
    stair: &ModularStairPlacement,
    floor: f32,
    to_world: impl Fn([f32; 3]) -> [f32; 3],
) -> Option<([f32; 3], [f32; 3])> {
    let start = lanes(stair)?.first()?.start;
    let base = to_world([0.; 3]);
    let ahead = to_world([0., 0., 1.]);
    Some((
        to_world([start.x, floor, start.z]),
        [ahead[0] - base[0], 0., ahead[2] - base[2]],
    ))
}

/// Bring back the objects of flights that OpenHood built with a wrong pose.
///
/// Its first build tool left the object on the upper floor at the corner
/// where the flight starts. The original keeps it in the first bottom slot,
/// so an object standing exactly in that corner cannot come from it.
/// Returns the number of moved objects.
pub(super) fn settle(package: &Package, objects: &mut [NativeObjectState]) -> usize {
    let stairs = read(package);
    let mut views = HashMap::new();
    let mut moved = 0;
    for object in objects {
        let Some(stair) = stairs.get(&(object.group, object.guid)) else {
            continue;
        };
        let (Some(pose), Some(location)) = (&mut object.transform, &mut object.location) else {
            continue;
        };
        if pose.parent.is_some() || location.level != stair.from.level {
            continue;
        }
        let view = views
            .entry(object.group)
            .or_insert_with(|| LotView::read(package, object.group));
        let Some(view) = view.as_ref() else {
            continue;
        };
        let floor = |x, z, level| view.stair_floor([x, z], level).ok();
        let to_world = |[x, y, z]: [f32; 3]| {
            let [x, z] = view.world_xz([x, z]);
            [x, y, z]
        };
        let from = stair.from;
        let in_corner = floor(from.x, from.z, from.level).is_some_and(|y| {
            let corner = to_world([from.x, y, from.z]);
            corner
                .iter()
                .zip(pose.position)
                .all(|(a, b)| (a - b).abs() < 0.01)
        });
        let Some(start) = lanes(stair).and_then(|lanes| Some(lanes.first()?.start)) else {
            continue;
        };
        let Some((position, rotation)) = floor(start.x, start.z, start.level)
            .filter(|_| in_corner)
            .and_then(|y| object_pose(stair, y, to_world))
            .and_then(|(position, facing)| Some((position, world_facing_rotation(facing)?)))
        else {
            continue;
        };
        pose.position = position;
        pose.rotation = rotation;
        (location.x, location.z, location.level) = (start.x, start.z, start.level);
        moved += 1;
    }
    moved
}

pub(super) fn close(a: PortalEndpoint, b: PortalEndpoint) -> bool {
    a.level == b.level && (a.x - b.x).abs() < 0.005 && (a.z - b.z).abs() < 0.005
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::lot::ModularStairPoint;

    #[test]
    #[ignore = "requires the Aurora Skies P01 saved world"]
    fn regenerated_pairs_match_every_saved_modular_stair_in_p01() -> anyhow::Result<()> {
        use oh_formats::{lot_routing, types};
        let path =
            std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("set OPENHOOD_TEST_SAVE_WORLD");
        let package = Package::open(std::path::PathBuf::from(path))?;
        let mut stairs = read(&package);
        let mut checked = 0;
        for entry in package
            .entries()
            .iter()
            .filter(|e| e.tgi.type_id == types::LOT_LOCATION)
        {
            let bytes = package.read(entry)?;
            let lot = lot_routing::parse(&bytes)?;
            let portals = lot.portal_costs()?;
            stairs.retain(|&(id, owner), stair| {
                if id != entry.tgi.instance {
                    return true;
                }
                assert!(
                    unchanged(stair, portals.iter().filter(|p| p.owner == owner)),
                    "stair {owner:016X}"
                );
                checked += 1;
                false
            });
        }
        assert!(stairs.is_empty());
        assert_eq!(checked, 188);
        Ok(())
    }

    #[test]
    fn consumes_each_matching_stair_lane_once_with_the_native_tolerance() {
        let stair = ModularStairPlacement {
            owner: 7,
            id: 1,
            state: None,
            orientation: 0,
            from: ModularStairPoint {
                x: 14.,
                z: 34.,
                level: 0,
            },
            to: ModularStairPoint {
                x: 14.25,
                z: 32.,
                level: 0,
            },
        };
        let portal = |z| PortalCost {
            owner: 7,
            cost: 5.0,
            start: PortalEndpoint {
                x: 14.87616,
                z,
                level: 0,
            },
            end: PortalEndpoint {
                x: 13.79407,
                z,
                level: 0,
            },
        };
        let mut portals = [portal(32.5), portal(33.5)];
        assert!(unchanged(&stair, portals.iter()));
        assert!(!unchanged(&stair, portals[..1].iter()));
        assert!(!unchanged(&stair, [portals[0], portals[0]].iter()));
        portals[0].end.x += 0.006;
        assert!(!unchanged(&stair, portals.iter()));
        portals[0] = portal(32.5);
        portals[0].start.level = 1;
        assert!(!unchanged(&stair, portals.iter()));
    }
}
