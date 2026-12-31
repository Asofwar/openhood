//! The overlap query is two-stage. Intersect the owner's registered
//! placement areas with the lot and pick up Sim bodies from every covered
//! tile. Scripts can then allow passage through individual neighbours.
use super::super::{lot_queries, QueryCandidates, Reader, QUERY_LOOKUP, READERS};
use super::{extents::with_geometry, overlap::SimBody, Lookup};
use crate::{
    route_plan::Unsupported,
    route_search::{
        planner::world_grid::bounds,
        world_lot::{LotPoint, LotView},
    },
};
use std::{cell::OnceCell, collections::HashSet, ffi::c_void, ptr};

const ENTRY: &str = "Query_GetObjectsOverlappingObject";

struct Snapshot {
    mount: u32,
    scripted: bool,
    matrix: [[f32; 4]; 4],
    found: Vec<(u64, bool)>,
}

pub(in crate::saved_native_reader) fn scripted(r: &Reader, id: u64) -> bool {
    r.components
        .get(&id)
        .is_some_and(|c| c.script_class.is_some())
        || r.dynamic.get(&id).is_some_and(|d| d.script.is_some())
}

/// `bodies` holds the Sims of one query, listed at its first tile.
pub(super) fn tile_sims(
    reader: &Reader,
    bodies: &OnceCell<Vec<(i32, SimBody)>>,
    lot: &LotView,
    level: i32,
    limits: [f32; 4],
    out: &mut Vec<u64>,
) -> Result<(), Unsupported> {
    let [w, d, _] = lot.grid_dimensions()?;
    let range = |lo: f32, hi: f32, size: u32| {
        (lo.floor().max(0.) as i32)..(hi.ceil().min(size as f32) as i32)
    };
    for z in range(limits[1], limits[3], d) {
        for x in range(limits[0], limits[2], w) {
            let bodies = bodies.get_or_init(|| SimBody::all(reader));
            let mut center = lot.world_tile_center([x, z], level as i8, |_| 0.)?;
            if matches!(lot.foundation_kind([x, z], level)?, Some(3 | 6)) {
                center[1] += 2.75;
            }
            let mut matches = QueryCandidates::default();
            let on_level = bodies.iter().filter(|(floor, _)| *floor == level);
            matches.add_range_matches(
                on_level.filter_map(|(_, body)| body.at(center, std::f32::consts::FRAC_1_SQRT_2)),
            );
            out.extend(matches.confirmed);
        }
    }
    Ok(())
}

fn gather(id: u64) -> Option<Snapshot> {
    let package = crate::save_resource_scope::active_package().ok()??;
    let result = with_geometry(id, ENTRY, |r, state, _, base, _| {
        let object = r.world.get(r.world.handle_for_guid(id)?)?;
        let loc = object.location?;
        let group = r.locations.get(&id).map_or(object.group, |p| p.lot);
        if !r.lot_ids.contains(&group) {
            return None;
        }
        let (frame, _) = crate::save_handles::lot_frame(&package, group).ok()?;
        lot_queries::with_world(r, Some(&package), |world| {
            let lot = world.lot(group).ok_or(Unsupported)?;
            let angle = if crate::saved_native_reader::keeps_angle(loc) {
                state.angle.unwrap_or_default()
            } else {
                world.placement_angle(id, group, frame.heading)?
            };
            let (s, c) = (angle + frame.heading).sin_cos();
            let [x, z] = lot.world_xz([loc.x, loc.z]);
            let y = lot.floor_at(
                LotPoint {
                    x: loc.x,
                    y: 0.,
                    z: loc.z,
                },
                base,
                false,
            )?;
            let matrix = [
                [c, 0., -s, 0.],
                [0., 1., 0., 0.],
                [s, 0., c, 0.],
                [x, y, z, 1.],
            ];
            let (mut hits, bodies) = (Vec::new(), OnceCell::new());
            if state.registered {
                for offset in state.placement_levels(5) {
                    let level = base.wrapping_add(i32::from(offset));
                    if lot.layer(level).is_none() {
                        continue;
                    }
                    for outline in world.placement_outlines(id, level, 5)? {
                        if let Some(limits) = bounds(&outline) {
                            tile_sims(r, &bodies, lot, level, limits, &mut hits)?;
                            hits.extend(world.lot_placement_ids(group, &outline, level)?)
                        }
                    }
                }
            }
            let mut seen = HashSet::new();
            let found = hits
                .into_iter()
                .filter(|&v| v != id && seen.insert(v))
                .map(|v| (v, scripted(r, v)))
                .collect();
            Ok(Snapshot {
                mount: r.handle,
                scripted: scripted(r, id),
                matrix,
                found,
            })
        })
        .ok()
    });
    match result {
        Lookup::Known(hits) => Some(hits),
        _ => None,
    }
}

pub(crate) fn overlapping_objects(token: *mut c_void, owner: u64) -> *mut c_void {
    if token.is_null() {
        return ptr::null_mut();
    }
    let Some(snapshot) = gather(owner) else {
        return ptr::null_mut();
    };
    let mut hits = QueryCandidates::default();
    for (id, script) in snapshot.found {
        if !snapshot.scripted
            || !script
            || !crate::script_events::allows_intersection(owner, id, &snapshot.matrix)
        {
            hits.confirmed.push(id);
        }
    }
    // The callback can move or delete objects and even unmount this save.
    {
        let Ok(readers) = READERS.lock() else {
            return ptr::null_mut();
        };
        let Some(r) = readers
            .active
            .as_ref()
            .filter(|r| r.handle == snapshot.mount)
        else {
            return ptr::null_mut();
        };
        hits.retain_queryable(r);
    }
    hits.result(token, ENTRY, QUERY_LOOKUP.get().copied(), ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::{super::overlap::visits, *};
    use crate::saved_native_reader::{
        index_node, placement::lot_mounted::tests::options, sight, sim_shape, RangeMatch,
    };
    use oh_world::native_objects::NativeObjectState;
    use std::time::{Duration, Instant};

    const RADIUS: f32 = std::f32::consts::FRAC_1_SQRT_2;

    /// One body measured on its own, as each tile did for every Sim.
    fn body_at(reader: &Reader, guid: u64, center: [f32; 3]) -> Option<RangeMatch> {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        if !object.spatial.query_visible
            || !(object.spatial.sim || reader.spatial_shapes.contains_key(&guid))
        {
            return None;
        }
        let Some((body, exact)) =
            sim_shape(reader, guid).and_then(|shape| sight::sim_record(reader, guid, shape))
        else {
            let near = sight::unshaped_in_range(reader, guid, center, RADIUS);
            return Some((guid, near, true, None));
        };
        let near = body.touches_range(exact, center, RADIUS);
        if near == Some(false) {
            return None;
        }
        let node = index_node(body.center, body.bound_squared.sqrt())?;
        visits(&node, center, RADIUS).then_some((guid, near, true, Some(node)))
    }

    fn tile_sims_one_by_one(
        reader: &Reader,
        lot: &LotView,
        level: i32,
        limits: [f32; 4],
        out: &mut Vec<u64>,
    ) -> Result<(), Unsupported> {
        let [w, d, _] = lot.grid_dimensions()?;
        let range = |lo: f32, hi: f32, size: u32| {
            (lo.floor().max(0.) as i32)..(hi.ceil().min(size as f32) as i32)
        };
        for z in range(limits[1], limits[3], d) {
            for x in range(limits[0], limits[2], w) {
                let mut center = lot.world_tile_center([x, z], level as i8, |_| 0.)?;
                if matches!(lot.foundation_kind([x, z], level)?, Some(3 | 6)) {
                    center[1] += 2.75;
                }
                let mut matches = QueryCandidates::default();
                matches.add_range_matches(reader.spatial_guids.iter().filter_map(|&id| {
                    let object = reader.world.get(reader.world.handle_for_guid(id)?)?;
                    let floor = reader.location_fields(object, object.location?)?.level;
                    if (if floor == i32::MAX { 0 } else { floor }) != level {
                        return None;
                    }
                    body_at(reader, id, center)
                }));
                out.extend(matches.confirmed);
            }
        }
        Ok(())
    }

    /// Asks for the tiles of the placement areas of many saved objects,
    /// and for the tiles around every Sim.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn the_sims_of_the_tiles_are_the_same_when_listed_once() {
        options::with_p01(|_| {
            let package = crate::save_resource_scope::active_package()
                .unwrap()
                .unwrap();
            let owners: Vec<u64> = {
                let readers = READERS.read().unwrap();
                let reader = readers.active.as_ref().unwrap();
                // Every Sim, and one of twenty of the many objects.
                let every =
                    |&(i, object): &(usize, &NativeObjectState)| object.spatial.sim || i % 20 == 0;
                let asked = reader.world.iter().enumerate().filter(every);
                asked.map(|(_, object)| object.guid).collect()
            };
            let (mut objects, mut areas, mut found, mut several) = (0, 0, 0, 0);
            let (mut before, mut after) = (Duration::ZERO, Duration::ZERO);
            for id in owners {
                let _ = with_geometry(id, ENTRY, |r, state, _, base, _| {
                    let object = r.world.get(r.world.handle_for_guid(id)?)?;
                    let at = object.location?;
                    let group = r.locations.get(&id).map_or(object.group, |p| p.lot);
                    if !r.lot_ids.contains(&group) {
                        return None;
                    }
                    lot_queries::with_world(r, Some(&package), |world| {
                        let lot = world.lot(group).ok_or(Unsupported)?;
                        let mut limits = Vec::new();
                        if state.registered {
                            for offset in state.placement_levels(5) {
                                let level = base.wrapping_add(i32::from(offset));
                                if lot.layer(level).is_some() {
                                    let outlines = world.placement_outlines(id, level, 5)?;
                                    limits.extend(
                                        outlines.iter().filter_map(|o| Some((level, bounds(o)?))),
                                    );
                                }
                            }
                        }
                        if object.spatial.sim {
                            let around = [at.x - 8., at.z - 8., at.x + 8., at.z + 8.];
                            limits.extend(
                                (base - 1..=base + 1)
                                    .filter(|&level| lot.layer(level).is_some())
                                    .map(|level| (level, around)),
                            );
                        }
                        let (mut old, mut new) = (Vec::new(), Vec::new());
                        let start = Instant::now();
                        for &(level, limits) in &limits {
                            tile_sims_one_by_one(r, lot, level, limits, &mut old)?;
                        }
                        before += start.elapsed();
                        let start = Instant::now();
                        let bodies = OnceCell::new();
                        for &(level, limits) in &limits {
                            tile_sims(r, &bodies, lot, level, limits, &mut new)?;
                        }
                        after += start.elapsed();
                        assert_eq!(old, new, "{id:016X}");
                        objects += usize::from(!limits.is_empty());
                        areas += limits.len();
                        found += new.len();
                        several += usize::from(new.iter().collect::<HashSet<_>>().len() > 1);
                        Ok(())
                    })
                    .ok()
                });
            }
            eprintln!(
                "TILES objects {objects} areas {areas} sims {found} several {several} \
                 before {before:?} after {after:?}"
            );
            assert!(objects > 100 && several > 0);
            assert!(after < before);
        });
    }
}
