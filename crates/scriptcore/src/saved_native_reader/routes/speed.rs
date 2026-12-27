//! Offline timing and exact records of saved route plans.
//!
//! The P01 save holds the routes its Sims were following when it was
//! written. Each is planned from its follower and then from every other
//! follower's position, which gives trips across the neighbourhood with the
//! real goals and filters. A managed portal question is answered with zero,
//! the answer a failed lock handler gives, so the passes are reproducible.
//! With `OPENHOOD_ROUTE_LOCKS=state` it is answered with its initial state
//! instead, as a handler that keeps a door's setting does, so every portal
//! of a lot asks in turn; `mixed` discourages half the portals.

use std::time::{Duration, Instant};

use super::*;

/// One plan: its inputs, the passes it took, the time and the full result.
pub(crate) struct PlanRecord {
    pub(crate) slot: usize,
    pub(crate) start: Option<[f32; 3]>,
    pub(crate) passes: usize,
    /// The managed questions asked, one per pass after the first before
    /// they were asked in batches.
    pub(crate) asked: usize,
    pub(crate) elapsed: Duration,
    /// The time of the final pass alone, the cost without replays.
    pub(crate) last: Duration,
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
    // The reader is released while the lock handler runs, as in the game.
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
    let mut edits = Edits::new(reader, &starts);
    drop(readers);
    starts.truncate(max_starts);
    let mut records = Vec::new();
    for (slot, handle) in routes {
        let requests = std::iter::once(Request::Plan)
            .chain(starts.iter().copied().map(Request::ReplanFromPosition));
        for request in requests {
            records.push(plan_once(package.as_deref(), slot, handle, request));
            let mut readers = super::super::READERS.lock().expect("reader lock");
            let reader = readers.active.as_mut().expect("mounted reader");
            edits.between_plans(reader, records.len());
        }
    }
    records
}

fn plan_once(package: Option<&Package>, slot: usize, handle: u32, request: Request) -> PlanRecord {
    let lock = || super::super::READERS.lock().expect("reader lock");
    let (previous, random, goals) = {
        let readers = lock();
        let reader = readers.active.as_ref().expect("mounted reader");
        let previous = route_at(reader, slot).borrow().snapshot();
        let random = reader.routes.random.borrow().clone();
        let goals = reader.routes.goal_locations.borrow().clone();
        (previous, random, goals)
    };
    static HISTORY: std::sync::Mutex<LockHistory> = std::sync::Mutex::new(LockHistory::new());
    let mut calls = PortalCalls::new(7).with_history(&HISTORY);
    let mut passes = 0;
    let started = Instant::now();
    let mut last;
    let outcome = loop {
        passes += 1;
        let readers = lock();
        let reader = readers.active.as_ref().expect("mounted reader");
        let pass = Instant::now();
        let outcome = run_plan(reader, package, handle, request, &calls);
        last = pass.elapsed();
        if calls.pending().is_none() || passes == 512 {
            break outcome;
        }
        let writes = super::super::READERS.writes();
        drop(readers);
        ask_batch(&mut calls, writes, handler);
    };
    let elapsed = started.elapsed();
    // Following the route smooths the connections of its parts.
    super::follow::lists::smooth(handle);
    let readers = lock();
    let reader = readers.active.as_ref().expect("mounted reader");
    let route = route_at(reader, slot);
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
        asked: calls.asked(),
        elapsed,
        last,
        text,
    }
}

fn route_at(reader: &Reader, slot: usize) -> &RefCell<Box<SavedRoute>> {
    let Some(Some(SavedPayload::Route(route))) = reader.payloads.get(slot) else {
        unreachable!("filtered to route payloads");
    };
    route
}

/// The managed lock handler: like the game's, it looks up the proxies of
/// the routing Sim and the portal and the portal's parent through the
/// natives, then answers.
fn handler(query: PortalQuery) -> Result<u32, Unsupported> {
    super::super::get_task(query.router, 0);
    super::super::get_task(query.owner, 0);
    super::super::parent_id(query.owner);
    Ok(answer(query))
}

/// The managed answer: zero, or by `OPENHOOD_ROUTE_LOCKS` the query's
/// initial state (`state`), or that state for half the portals and
/// discouraged for the rest (`mixed`), which defeats most guesses.
fn answer(query: PortalQuery) -> u32 {
    use crate::route_search::planner::portal_state::{DISCOURAGED, LOCKED, UNLOCKED};
    static MODE: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    let mode = *MODE.get_or_init(|| match std::env::var("OPENHOOD_ROUTE_LOCKS").as_deref() {
        Ok("state") => Some(false),
        Ok("mixed") => Some(true),
        _ => None,
    });
    match mode {
        None => 0,
        Some(true) if (query.owner ^ u64::from(query.from)) & 1 == 1 => DISCOURAGED,
        Some(_) if query.initially_locked => LOCKED,
        Some(_) => UNLOCKED,
    }
}

fn env_number(name: &str) -> Option<usize> {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
}

/// World edits of the benchmark, read once per test process:
///
/// - `OPENHOOD_ROUTE_LOCKS=1` (`state`, `mixed`) turns on every lot's portal lock
///   callbacks, as scripts do for lots with locked doors;
/// - `OPENHOOD_ROUTE_HIDE=n` hides the footprints of the `n` objects with
///   routing shapes nearest to the followers before the first plan, as if
///   they were picked up, so plans meet edited lot geometry;
/// - `OPENHOOD_ROUTE_EDIT_EVERY=k` hides the next nearest object after
///   every `k` plans, so later plans must see a changed lot table.
struct Edits {
    owners: Vec<u64>,
    every: Option<usize>,
}

impl Edits {
    fn new(reader: &mut Reader, followers: &[[f32; 3]]) -> Self {
        static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let every = env_number("OPENHOOD_ROUTE_EDIT_EVERY").filter(|&k| k > 0);
        let mut edits = Self {
            owners: Vec::new(),
            every,
        };
        // Later rounds plan in the world the first round left.
        if STARTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            edits.every = None;
            return edits;
        }
        let Some(routing) = reader.routing.as_mut() else {
            return edits;
        };
        if std::env::var_os("OPENHOOD_ROUTE_LOCKS")
            .is_some_and(|value| ["1", "state", "mixed"].iter().any(|mode| value == *mode))
        {
            let lots: Vec<u64> = routing.portal_locks.keys().copied().collect();
            for &lot in &lots {
                routing.set_portal_lock(lot, true);
            }
            println!("ROUTE_SPEED_LOCKED {}", lots.len());
        }
        let mut nearest: Vec<(f32, u64)> = (0..u32::try_from(reader.world.len() * 2)
            .unwrap_or(u32::MAX))
            .filter_map(|handle| reader.world.get(handle))
            .filter(|object| routing.has_owner(object.guid))
            .filter_map(|object| {
                let [x, _, z] = object.world_position()?;
                let distance = followers
                    .iter()
                    .map(|[fx, _, fz]| (fx - x).hypot(fz - z))
                    .fold(f32::INFINITY, f32::min);
                Some((distance, object.guid))
            })
            .collect();
        nearest.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        edits.owners = nearest.into_iter().map(|(_, guid)| guid).collect();
        let mut hidden = 0;
        for _ in 0..env_number("OPENHOOD_ROUTE_HIDE").unwrap_or(0) {
            hidden += usize::from(edits.hide_next(reader));
        }
        if hidden > 0 {
            println!("ROUTE_SPEED_HIDDEN {hidden}");
        }
        edits
    }

    /// Hides the nearest object that still has shapes.
    fn hide_next(&mut self, reader: &mut Reader) -> bool {
        let Some(routing) = reader.routing.as_mut() else {
            return false;
        };
        while !self.owners.is_empty() {
            let owner = self.owners.remove(0);
            if routing.remove_owner_shapes(owner) {
                return true;
            }
        }
        false
    }

    fn between_plans(&mut self, reader: &mut Reader, done: usize) {
        if self.every.is_some_and(|every| done % every == 0) && self.hide_next(reader) {
            println!("ROUTE_SPEED_EDIT after={done}");
        }
    }
}

/// What one Sim that starts and stops costs the next search, among `others`
/// that stand on the lot with the most shapes. Microseconds, in the order
/// taking the contour out, the search after it, registering it again and the
/// search after that; the median and the largest of each.
pub(crate) fn time_sim_stops(others: u64) -> [(f64, f64); 4] {
    const FIRST: u64 = 0x5151_0000;
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let mut readers = super::super::READERS.lock().expect("reader lock");
    let reader = readers.active.as_mut().expect("mounted reader");
    let cache = &reader.routes.cache;
    let routing = reader.routing.as_mut().expect("routing");
    cache.fill(routing, || package);
    let mut shapes = std::collections::HashMap::<u64, usize>::new();
    for (lot, _) in routing.saved_shapes() {
        *shapes.entry(lot.id()).or_default() += 1;
    }
    let (&lot, &most) = shapes
        .iter()
        .max_by_key(|&(&lot, &count)| (count, lot))
        .expect("shapes");
    let to = *routing.placement(lot).expect("placement");
    let around = |guid: u64| -> Vec<[f32; 2]> {
        let place = guid - FIRST;
        let (x, z) = ((place % 8) as f32 * 2. + 2., (place / 8) as f32 * 2. + 2.);
        [[-0.2, -0.3], [-0.2, 0.3], [0.2, 0.3], [0.2, -0.3]]
            .map(|[u, v]: [f32; 2]| {
                let [x, _, z] = to.local_to_world([x + u, 0., z + v]);
                [x, z]
            })
            .to_vec()
    };
    let stop = |routing: &mut crate::saved_world_routing::SavedWorldRouting, guid| {
        let placed = routing.register_sim_contour(guid, (lot, 0), 0, around(guid), true, None);
        placed.expect("a contour");
    };
    for guid in FIRST..FIRST + others + 1 {
        stop(routing, guid);
    }
    cache.edited_portals(routing).expect("tables");
    let mut times: [Vec<f64>; 4] = Default::default();
    let mut timed = |step: usize, run: &mut dyn FnMut()| {
        let started = Instant::now();
        run();
        times[step].push(started.elapsed().as_secs_f64() * 1e6);
    };
    for _ in 0..200 {
        timed(0, &mut || {
            routing.clear_sim_contour(FIRST).expect("cleared")
        });
        timed(1, &mut || drop(cache.edited_portals(routing)));
        timed(2, &mut || stop(routing, FIRST));
        timed(3, &mut || drop(cache.edited_portals(routing)));
    }
    println!("SIM_STOP_LOT lot={lot:016X} shapes={most} others={others}");
    for guid in FIRST..FIRST + others + 1 {
        routing.clear_sim_contour(guid).expect("cleared");
    }
    times.map(|mut times| {
        times.sort_unstable_by(f64::total_cmp);
        (times[times.len() / 2], times[times.len() - 1])
    })
}
