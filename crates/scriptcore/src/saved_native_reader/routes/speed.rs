//! Offline timing and exact records of saved route plans.
//!
//! The P01 save holds the routes its Sims were following when it was
//! written. Each is planned from its follower and then from every other
//! follower's position, which gives trips across the neighbourhood with the
//! real goals and filters. A managed portal question is answered with zero,
//! the answer a failed lock handler gives, so the passes are reproducible.

use std::time::{Duration, Instant};

use super::*;

/// One plan: its inputs, the passes it took, the time and the full result.
pub(crate) struct PlanRecord {
    pub(crate) slot: usize,
    pub(crate) start: Option<[f32; 3]>,
    pub(crate) passes: usize,
    pub(crate) elapsed: Duration,
    /// Outcome bytes and every field the plan may write, in `Debug` form.
    pub(crate) text: String,
}

/// Plans every saved route of the mounted reader from its follower and
/// from each start. Every plan begins from the same route, goal locations
/// and random stream, which are restored afterwards.
pub(crate) fn plan_saved_routes(max_starts: usize) -> Vec<PlanRecord> {
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let mut readers = super::super::READERS.lock().expect("reader lock");
    let reader = readers.active.as_mut().expect("mounted reader");
    *reader.routes.random.get_mut() = NativeRandom::new(1);
    reader.routes.goal_locations.get_mut().clear();
    // Scripts request handles for saved payloads; give each route one.
    let routes: Vec<(usize, u32)> = (0..reader.payloads.len())
        .filter(|&slot| matches!(reader.payloads[slot], Some(SavedPayload::Route(_))))
        .map(|slot| (slot, 0x7e00_0000 | slot as u32))
        .collect();
    for &(slot, handle) in &routes {
        reader.object_handles.insert(handle, slot);
    }
    hide_footprints(reader);
    let reader = &*reader;
    // Each follower's position is a start for every other route.
    let mut starts: Vec<[f32; 3]> = Vec::new();
    for &(slot, _) in &routes {
        let Some(Some(SavedPayload::Route(route))) = reader.payloads.get(slot) else {
            continue;
        };
        let guid = route.borrow().follower();
        if let Ok(Some(pose)) = follower_pose(&reader.world, &reader.dynamic, guid) {
            if !starts.contains(&pose.position) {
                starts.push(pose.position);
            }
        }
    }
    starts.truncate(max_starts);
    let mut records = Vec::new();
    for (slot, handle) in routes {
        let requests = std::iter::once(Request::Plan)
            .chain(starts.iter().copied().map(Request::ReplanFromPosition));
        for request in requests {
            records.push(plan_once(reader, package.as_deref(), slot, handle, request));
        }
    }
    records
}

fn plan_once(
    reader: &Reader,
    package: Option<&Package>,
    slot: usize,
    handle: u32,
    request: Request,
) -> PlanRecord {
    let Some(Some(SavedPayload::Route(route))) = reader.payloads.get(slot) else {
        unreachable!("filtered to route payloads");
    };
    let previous = route.borrow().snapshot();
    let random = reader.routes.random.borrow().clone();
    let goals = reader.routes.goal_locations.borrow().clone();
    let mut calls = PortalCalls::new(7);
    let mut passes = 0;
    let started = Instant::now();
    let outcome = loop {
        passes += 1;
        let outcome = run_plan(reader, package, handle, request, &calls);
        match calls.pending() {
            Some(query) if passes < 64 => calls.resume(query, Ok(0)),
            _ => break outcome,
        }
    };
    let elapsed = started.elapsed();
    let text = {
        let route = route.borrow();
        format!(
            "{outcome:?} finished={} {:?} {:?}",
            calls.finished(),
            route.plan_state(),
            route.snapshot_words()
        )
    };
    route.borrow_mut().restore(previous);
    *reader.routes.random.borrow_mut() = random;
    *reader.routes.goal_locations.borrow_mut() = goals;
    PlanRecord {
        slot,
        start: match request {
            Request::ReplanFromPosition(start) => Some(start),
            _ => None,
        },
        passes,
        elapsed,
        text,
    }
}

/// `OPENHOOD_ROUTE_HIDE=n` hides the footprints of the first `n` objects
/// that have routing shapes, like a live world after objects were picked
/// up: every plan then sees edited lot geometry.
fn hide_footprints(reader: &mut Reader) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    // `OPENHOOD_ROUTE_LOCKS=1` turns on every lot's portal lock callbacks,
    // as scripts do for lots with locked doors.
    if std::env::var_os("OPENHOOD_ROUTE_LOCKS").is_some() {
        if let Some(routing) = reader.routing.as_mut() {
            let lots: Vec<u64> = routing.portal_locks.keys().copied().collect();
            for &lot in &lots {
                routing.set_portal_lock(lot, true);
            }
            println!("ROUTE_SPEED_LOCKED {}", lots.len());
        }
    }
    let Some(count) = std::env::var("OPENHOOD_ROUTE_HIDE")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
    else {
        return;
    };
    let Some(routing) = reader.routing.as_mut() else {
        return;
    };
    let mut hidden = 0;
    for handle in 0..u32::try_from(reader.world.len() * 2).unwrap_or(u32::MAX) {
        if hidden == count {
            break;
        }
        let Some(guid) = reader.world.get(handle).map(|object| object.guid) else {
            continue;
        };
        if routing.has_owner(guid) && routing.remove_owner_shapes(guid) {
            hidden += 1;
        }
    }
    println!("ROUTE_SPEED_HIDDEN {hidden}");
}
