//! Land and water placement share the same array ownership convention.
use super::{ground_height, placement_pqi, record_unimplemented, road_places, READERS};
use crate::{
    road_network::RoadPlace,
    route_plan::Unsupported,
    route_search::{
        unreadable,
        world::{RouteFilter, SavedSearchWorld},
        SearchWorld,
    },
};
use std::ffi::c_void;

fn gather(
    id: u64,
    start: [f32; 3],
    count: u32,
    raised: Option<bool>,
    stage: &mut &'static str,
) -> Result<Vec<RoadPlace>, Unsupported> {
    unreadable::clear();
    let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
    let readers = READERS.lock().map_err(|_| Unsupported)?;
    let Some(reader) = readers.active.as_ref() else {
        return Ok(vec![]);
    };
    let Some(subject) = reader
        .world
        .handle_for_guid(id)
        .and_then(|h| reader.world.get(h))
    else {
        return Ok(vec![]);
    };
    let package = package.as_deref().ok_or(Unsupported)?;
    let ground = |x, z| ground_height(reader, package, x, z);
    let world = SavedSearchWorld::from_routing(
        reader,
        package,
        &reader.routes.cache,
        &ground,
        Default::default(),
        RouteFilter::default(),
        None,
    )
    .ok_or(Unsupported)?;
    let find = || {
        world.world_failure()?;
        let results = if let Some(raised) = raised {
            let Some(pose) = reader.world.current_rigid_transform(id) else {
                return Ok(Vec::new());
            };
            world.shore_places(
                pose.position,
                start,
                count,
                raised,
                super::steering_flags(id)?,
            )?
        } else {
            world.disembark(start, count, |pose| {
                placement_pqi::place(reader, package, subject, 0, &[], pose)
            })?
        };
        world.world_failure()?;
        Ok(results)
    };
    find().inspect_err(|_| *stage = world.last_stage())
}

/// `OPENHOOD_ROUTE_TRACE` names the last step of a refused search and the
/// object whose shape it could not read.
fn refused_line(entry: &str, id: u64, [x, y, z]: [f32; 3], stage: &str) -> String {
    format!(
        "ROUTE_NOTE stage=shore entry={entry} object={id:016X} point={x},{y},{z} refused_at={stage}{}",
        unreadable::suffix()
    )
}

#[allow(unsafe_code)]
pub(crate) unsafe fn arrays(
    id: u64,
    start: *const c_void,
    count: u32,
    raised: Option<bool>,
    positions: *mut c_void,
    rotations: *mut c_void,
) -> i8 {
    // SAFETY: The wrapper keeps the two distinct output slots alive until adoption.
    unsafe {
        emit(id, start, count, raised, |entry, places| {
            road_places::write_arrays(entry, places, positions, rotations)
        })
    }
}

#[allow(unsafe_code)]
pub(super) unsafe fn emit(
    id: u64,
    start: *const c_void,
    count: u32,
    raised: Option<bool>,
    publish: impl FnOnce(&'static str, &[RoadPlace]) -> i8,
) -> i8 {
    let entry = if raised.is_some() {
        "World_FindPlacesOnShoreline"
    } else {
        "World_FindPlacesToDisembarkOnShoreline"
    };
    let Some(start) = (unsafe { placement_pqi::vector::<3>(start) }) else {
        return 0;
    };
    let mut stage = "shore.world";
    let places = match gather(id, start, count, raised, &mut stage) {
        Ok(p) if p.is_empty() => return 0,
        Ok(p) => p,
        Err(_) => {
            if std::env::var_os("OPENHOOD_ROUTE_TRACE").is_some() {
                eprintln!("{}", refused_line(entry, id, start, stage));
            }
            record_unimplemented(entry);
            return 0;
        }
    };
    publish(entry, &places)
}

/// The places that the script call gets, or `None` for a refused search.
#[cfg(test)]
pub(crate) fn places_on_shore(id: u64, start: [f32; 3]) -> Option<Vec<RoadPlace>> {
    let mut stage = "";
    let found = gather(id, start, 6, Some(false), &mut stage);
    if found.is_err() {
        eprintln!(
            "{}",
            refused_line("World_FindPlacesOnShoreline", id, start, stage)
        );
    }
    found.ok()
}

/// Every lot wants its scripts asked about the doors of a plan.
#[cfg(test)]
pub(crate) fn ask_scripts_everywhere() {
    let mut readers = READERS.lock().unwrap();
    let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
    let lots: Vec<u64> = routing.portal_locks.keys().copied().collect();
    for lot in lots {
        assert!(routing.set_portal_lock(lot, true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_search_names_its_step_and_the_unreadable_object() {
        unreadable::clear();
        let line = |stage| refused_line("World_FindPlacesOnShoreline", 7, [1.0, 2.5, 3.0], stage);
        assert_eq!(
            line("shore.walk"),
            "ROUTE_NOTE stage=shore entry=World_FindPlacesOnShoreline \
             object=0000000000000007 point=1,2.5,3 refused_at=shore.walk"
        );
        assert_eq!(unreadable::refuse(17), Unsupported);
        assert!(line("shore.walk")
            .ends_with(" refused_at=shore.walk unreadable_shape=0000000000000011"));
        unreadable::clear();
    }
}
