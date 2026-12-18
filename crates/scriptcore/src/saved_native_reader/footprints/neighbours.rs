//! The overlap query is two-stage. Intersect the owner's registered
//! placement areas with the lot and pick up Sim bodies from every covered
//! tile. Scripts can then allow passage through individual neighbours.
use super::super::{lot_queries, QueryCandidates, Reader, QUERY_LOOKUP, READERS};
use super::{extents::with_geometry, overlap::Area, Lookup};
use crate::{
    route_plan::Unsupported,
    route_search::{
        planner::world_grid::bounds,
        world_lot::{LotPoint, LotView},
    },
};
use std::{collections::HashSet, ffi::c_void, ptr};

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

pub(in crate::saved_native_reader) fn tile_sims(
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
                Area::body_at(reader, id, center, std::f32::consts::FRAC_1_SQRT_2)
            }));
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
            let angle = if loc.flags & 0x80 != 0 {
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
            let mut hits = Vec::new();
            if state.registered {
                for offset in state.placement_levels(5) {
                    let level = base.wrapping_add(i32::from(offset));
                    if lot.layer(level).is_none() {
                        continue;
                    }
                    for outline in world.placement_outlines(id, level, 5)? {
                        if let Some(limits) = bounds(&outline) {
                            tile_sims(r, lot, level, limits, &mut hits)?;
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
