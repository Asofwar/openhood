//! Search resources and optional per-slot diagnostics for one mounted save.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    io::Write,
};

use oh_dbpf::Package;

use super::{
    follower_pose, ground_height, ground_height_with, terrain_type_with, Reader, SavedPayload,
};
use crate::{
    route_plan::{Unsupported, RESULT_SIZE},
    route_search::{
        goal_adjustment::GoalLocation,
        scoring::NativeRandom,
        unreadable,
        world::{RouteFilter, SavedSearchWorld, SearchCache},
        world_callbacks::{Batch, BatchEnd, LockHistory, PortalCalls, PortalQuery},
        world_candidate::WorldSources,
        SearchWorld, TsRouteSearch,
    },
    save_handles::streams::KeptStreams,
    saved_routes::{replan_unavailable, SavedRoute},
};

/// The status of a plan that found a route.
const PLANNED: u32 = 1;

type Outcome = Result<[u8; RESULT_SIZE], Unsupported>;

pub(crate) mod avoidance;
pub(in crate::saved_native_reader) mod built_lots;
pub(crate) mod create;
pub(super) mod deck_owners;
pub(crate) mod display;
pub(super) mod door_portals;
pub(crate) mod edited_lots;
pub(crate) mod events;
pub(super) mod follow;
pub(super) mod obstruction;
pub(crate) mod portal_fill;
mod refusals;
pub(super) mod slot_portals;

/// Tracing must never wait for a reader while recording a native call.
/// With route tracing enabled include the live animation graph identities.
pub(crate) fn route_start_argument(handle: u32, spec: [u8; 16]) -> serde_json::Value {
    use serde_json::json;
    let mut data = json!({"spec": spec});
    let Ok(readers) = super::READERS.try_lock() else {
        return data;
    };
    let Some(reader) = readers.active.as_ref().filter(|r| r.routes.trace.is_some()) else {
        return data;
    };
    let Some(SavedPayload::Route(route)) = reader
        .object_handles
        .get(&handle)
        .and_then(|&slot| reader.payloads.get(slot)?.as_ref())
    else {
        return data;
    };
    let Ok(route) = route.try_borrow() else {
        return data;
    };
    let guid = route.follower();
    data["follower"] = json!(format!("{guid:016X}"));
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
    else {
        return data;
    };
    data["steering"] = json!(object.spatial.steering);
    data["steering_kind"] = json!(object.spatial.steering_kind);
    data["sacs"] = json!(object.sacs);
    if let Some((rig, controllers)) = reader.animation_rigs.get(&guid) {
        data["rig"] = json!(format!("{:016X}", rig.instance));
        data["controllers"] = json!(controllers);
    }
    data["camera"] = json!(reader.applied_camera.is_some());
    let ordinals = reader.sacs_drivers.get(&guid);
    data["driver_slots"] = json!(ordinals);
    let drivers = ordinals
        .into_iter()
        .flatten()
        .filter_map(|&index| {
            let SavedPayload::Driver(driver) = reader
                .payloads
                .get(usize::try_from(index).ok()?)?
                .as_ref()?
            else {
                return None;
            };
            let (key, actors) = driver.route_trace_key();
            Some(json!({"slot": index, "graph": format!("{:016X}",key.instance), "actors": actors}))
        })
        .collect::<Vec<_>>();
    data["drivers"] = json!(drivers);
    data
}

pub(super) struct State {
    pub(super) cache: SearchCache,
    /// Water coverage must be recomputed even when a deleted lot no longer
    /// has a portal entry or a dirty elevation grid.
    pub(super) layout_changed: bool,
    pub(super) followers: BTreeMap<u64, follow::Follower>,
    stairs: BTreeMap<u64, follow::stairs::Traverse>,
    pub(super) intervals: BTreeMap<u64, follow::TravelClock>,
    run_id: u64,
    random: RefCell<NativeRandom>,
    goal_locations: RefCell<BTreeMap<usize, GoalLocation>>,
    free_route_slots: Vec<usize>,
    display: display::Options,
    events: events::Arguments,
    completed: u64,
    /// Plans without a route by the object that asked, for the hourly trace.
    refused_plans: RefCell<BTreeMap<u64, u32>>,
    trace: Option<Trace>,
    /// Plans that could not be answered, by cause; reported without a trace.
    refusals: RefCell<refusals::Refusals>,
    /// Engine fallbacks taken instead of stopping, by stage; reported without a trace.
    fallbacks: RefCell<BTreeMap<&'static str, u64>>,
    /// Kinds of Sims (style, age, gender, species) and stair directions
    /// already named as having no stair animation.
    pub(super) unanimated_stairs: std::collections::BTreeSet<([u32; 4], i32)>,
    /// Follower runs already refused at a stage of the frame step.
    pub(super) refused: std::collections::BTreeSet<(u64, u64, &'static str)>,
    /// Effects the present clip of a gait has started, by who walks and by
    /// the name of the start event.
    pub(super) gait_effects: BTreeMap<u64, BTreeMap<u32, u64>>,
}

impl State {
    /// Whether `OPENHOOD_ROUTE_TRACE` turned the route trace on.
    pub(super) fn tracing(&self) -> bool {
        self.trace.is_some()
    }

    pub(super) fn new() -> Self {
        let seed = crate::random::configured_seed().unwrap_or_else(crate::random::clock_seed);
        Self {
            cache: SearchCache::default(),
            layout_changed: false,
            followers: BTreeMap::new(),
            stairs: BTreeMap::new(),
            intervals: BTreeMap::new(),
            run_id: 0,
            random: RefCell::new(NativeRandom::new(seed)),
            goal_locations: RefCell::default(),
            free_route_slots: Vec::new(),
            display: display::Options::default(),
            events: events::Arguments::default(),
            completed: 0,
            refused_plans: RefCell::default(),
            trace: Trace::new(std::env::var("OPENHOOD_ROUTE_TRACE").as_deref().ok()),
            refusals: RefCell::default(),
            fallbacks: RefCell::default(),
            unanimated_stairs: Default::default(),
            refused: Default::default(),
            gait_effects: BTreeMap::new(),
        }
    }

    pub(super) fn count_fallback(&self, stage: &'static str) {
        *self.fallbacks.borrow_mut().entry(stage).or_default() += 1;
    }

    /// An object that follows a route without a path, for tests of its body.
    #[cfg(test)]
    pub(super) fn add_test_follower(&mut self, guid: u64) {
        self.followers
            .insert(guid, follow::Follower::without_paths());
    }

    /// A destroyed object leaves no controller, portal traverse or clock behind.
    pub(super) fn forget(&mut self, guid: u64) {
        self.followers.remove(&guid);
        self.stairs.remove(&guid);
        self.intervals.remove(&guid);
        self.refused_plans.get_mut().remove(&guid);
    }

    pub(super) fn invalidate_lot_layout(&mut self) {
        self.cache = SearchCache::default();
        self.layout_changed = true;
    }
}

struct Attempt {
    outcome: Outcome,
    stage: &'static str,
    plan_trace: String,
    /// The owner of the shape that a refused search could not read.
    unreadable: Option<u64>,
    /// The moved goal that a finished call publishes.
    goal: Option<(usize, GoalLocation)>,
}

/// A plan of a pass that guessed answers of the scripts.
pub(crate) struct GuessedPlan {
    route: crate::saved_routes::PlanSnapshot,
    random: NativeRandom,
    attempt: Attempt,
}

impl Attempt {
    fn unavailable(stage: &'static str) -> Self {
        Self {
            outcome: Err(Unsupported),
            stage,
            plan_trace: String::new(),
            unreadable: None,
            goal: None,
        }
    }

    fn status(&self) -> u32 {
        let bytes = self.outcome.unwrap_or_else(|_| replan_unavailable());
        u32::from_le_bytes(*bytes.first_chunk().unwrap())
    }
}

#[allow(clippy::too_many_arguments)]
fn search(
    reader: &Reader,
    package: Option<&Package>,
    filter: RouteFilter,
    goal: Option<usize>,
    random: &mut NativeRandom,
    calls: Option<&PortalCalls>,
    traced: bool,
    run: impl FnOnce(&mut TsRouteSearch<'_, SavedSearchWorld<'_>>) -> Outcome,
) -> Attempt {
    crate::native_profile::stages("route.world", || {
        search_world(reader, package, filter, goal, random, calls, traced, run)
    })
}

#[allow(clippy::too_many_arguments)]
fn search_world(
    reader: &Reader,
    package: Option<&Package>,
    filter: RouteFilter,
    goal: Option<usize>,
    random: &mut NativeRandom,
    calls: Option<&PortalCalls>,
    traced: bool,
    run: impl FnOnce(&mut TsRouteSearch<'_, SavedSearchWorld<'_>>) -> Outcome,
) -> Attempt {
    let Some(package) = package else {
        return Attempt::unavailable("world.package");
    };
    if reader.routing.is_none() {
        return Attempt::unavailable("world.routing");
    }
    // These closures must never acquire READERS again.
    let streams = KeptStreams::new(package);
    let ground = |x, z| ground_height_with(reader, &streams, x, z);
    let surface = |x, z| terrain_type_with(reader, Some(&streams), x, z, 0).map(|kind| kind as u32);
    let sources = WorldSources {
        surface: Some(&surface),
        ..WorldSources::default()
    };
    let Some(mut world) = SavedSearchWorld::from_routing(
        reader,
        package,
        &reader.routes.cache,
        &ground,
        sources,
        filter,
        calls,
    ) else {
        return Attempt::unavailable("world.lots");
    };
    if world.world_failure().is_err() {
        return Attempt::unavailable(world.last_stage());
    }
    if let Some(ordinal) = goal {
        world
            .adjustment
            .replace(reader.routes.goal_locations.borrow().get(&ordinal).cloned());
    }
    world.plan_trace = traced.then(RefCell::default);
    unreadable::clear();
    let outcome = run(&mut TsRouteSearch {
        world: &world,
        random,
    });
    let stage = world.last_stage();
    let unreadable = outcome.err().and_then(|_| unreadable::owner());
    let mut moved = goal.zip(world.adjustment.into_inner());
    // Probes and interrupted callback passes only observe committed edits.
    if calls.is_some_and(PortalCalls::finished) {
        publish_goal(reader, moved.take());
    }
    let mut plan_trace = world
        .plan_trace
        .map(RefCell::into_inner)
        .unwrap_or_default();
    if outcome.is_err() {
        plan_trace += &unreadable::suffix();
    }
    Attempt {
        outcome,
        stage,
        plan_trace,
        unreadable,
        goal: moved,
    }
}

fn publish_goal(reader: &Reader, moved: Option<(usize, GoalLocation)>) {
    if let Some((ordinal, value)) = moved {
        let mut goals = reader.routes.goal_locations.borrow_mut();
        goals.insert(ordinal, value);
    }
}

#[derive(Clone, Copy)]
pub(super) enum Request {
    Plan,
    PlanFromPoint([f32; 3]),
    Replan,
    ReplanFromPosition([f32; 3]),
}

impl Request {
    fn entry(self) -> &'static str {
        match self {
            Self::Plan => "Route_Plan",
            Self::PlanFromPoint(_) => "Route_PlanFromPoint",
            Self::Replan => "Route_Replan",
            Self::ReplanFromPosition(_) => "Route_ReplanFromPosition",
        }
    }
}

fn run_plan(
    reader: &Reader,
    package: Option<&Package>,
    handle: u32,
    request: Request,
    calls: &PortalCalls,
) -> Outcome {
    let entry = request.entry();
    let slot = reader.object_handles.get(&handle).copied();
    let route = slot.and_then(|slot| reader.payloads.get(slot)?.as_ref());
    // An unknown handle may refer to an unrestored object. Keep the diagnostic.
    let Some(SavedPayload::Route(route)) = route else {
        if reader.routes.trace.is_some() {
            let _ = writeln!(std::io::stderr(), "ROUTE_CALL entry={entry} handle={handle:08X} slot=unknown status=2 unsupported=true stage=handle");
        }
        let kind = if slot.is_some() {
            "no_route"
        } else {
            "unknown"
        };
        let details = format!(" handle={handle:08X} payload={kind}");
        refusals::early(reader, entry, "handle", &details);
        return Err(Unsupported);
    };
    let Ok(mut route) = route.try_borrow_mut() else {
        refusals::early(
            reader,
            entry,
            "route.busy",
            &format!(" handle={handle:08X}"),
        );
        return Err(Unsupported);
    };
    let follower = follower_pose(&reader.world, &reader.dynamic, route.follower());
    let previous = route.snapshot();
    let mut random = reader.routes.random.borrow().clone();
    let run = |route: &mut SavedRoute, search: &mut TsRouteSearch<'_, SavedSearchWorld<'_>>| {
        match request {
            Request::Plan => route.plan(follower, search),
            Request::PlanFromPoint(point) => {
                let start = search.world.plan_from_point_start(point)?;
                route.plan_from_point(start, follower, search)
            }
            Request::Replan => route.replan(follower, search),
            Request::ReplanFromPosition(start) => {
                route.replan_from_position(start, follower, search)
            }
        }
    };
    let mut attempt = if let Some(plan) = calls.confirmed(super::READERS.writes()) {
        route.restore(plan.route);
        random = plan.random;
        let mut attempt = plan.attempt;
        publish_goal(reader, attempt.goal.take());
        attempt
    } else {
        search(
            reader,
            package,
            route.filter_copy(),
            route.goal_ordinal(),
            &mut random,
            Some(calls),
            reader.routes.trace.is_some(),
            |search| run(&mut route, search),
        )
    };
    let refused = attempt.outcome.is_err() && calls.pending().is_none();
    let refused_stage = if calls.finished() {
        attempt.stage
    } else {
        calls.refusal()
    };
    let due = refused.then(|| {
        let mut refusals = reader.routes.refusals.borrow_mut();
        refusals.count(entry, refused_stage, attempt.unreadable)
    });
    if let Some(count) = due.flatten() {
        let mut line = refusals::line(reader, request, &route, refused_stage, count);
        if reader.routes.trace.is_some() || !calls.finished() {
            line += &attempt.plan_trace;
        } else {
            // The same search again, with the answers the scripts gave. What
            // it writes to the route and its goal is dropped.
            let after = route.snapshot();
            let goals = reader.routes.goal_locations.borrow().clone();
            route.restore(previous.clone());
            let second = search(
                reader,
                package,
                route.filter_copy(),
                route.goal_ordinal(),
                &mut reader.routes.random.borrow().clone(),
                Some(&calls.again()),
                true,
                |search| run(&mut route, search),
            );
            route.restore(after);
            reader.routes.goal_locations.replace(goals);
            line += &refusals::repeated(&attempt, &second);
        }
        if let Some(owner) = attempt.unreadable {
            line += &refusals::lost_shape(reader, owner);
        }
        refusals::write(line);
    }
    if calls.finished() {
        *reader.routes.random.borrow_mut() = random;
    } else {
        let guessed = route.snapshot();
        route.restore(previous);
        if calls.pending().is_some() {
            // A refused plan runs again, which names its cause.
            if attempt.outcome.is_ok() {
                let plan = GuessedPlan {
                    route: guessed,
                    random,
                    attempt,
                };
                calls.keep(plan, super::READERS.writes());
            }
            return Err(Unsupported);
        }
        attempt.outcome = Err(Unsupported);
        attempt.stage = calls.refusal();
    }
    if attempt.status() != PLANNED {
        let mut refused = reader.routes.refused_plans.borrow_mut();
        *refused.entry(route.follower()).or_default() += 1;
    }
    if let (Some(trace), Some(slot)) = (&reader.routes.trace, slot) {
        trace.record(slot, &attempt);
        let _ = writeln!(std::io::stderr(),
            "ROUTE_CALL entry={entry} handle={handle:08X} slot={slot} status={} unsupported={} stage={} follower={:016X}{}",
            attempt.status(), attempt.outcome.is_err(), attempt.stage, route.follower(), attempt.plan_trace);
    }
    attempt.outcome
}

/// A plan or replan on the same registered route, including portal callbacks.
pub(super) fn registered(handle: u32, request: Request) -> [u8; RESULT_SIZE] {
    let package = crate::save_resource_scope::active_package().ok().flatten();
    dispatch(
        request.entry(),
        |reader, calls| run_plan(reader, package.as_deref(), handle, request, calls),
        crate::route_lock_bridge::portal_locked,
    )
}

/// Plans a route. If managed code started another plan, its changes win.
fn dispatch(
    entry: &'static str,
    run: impl FnMut(&Reader, &PortalCalls) -> Outcome,
    invoke: impl FnMut(PortalQuery) -> Result<u32, Unsupported>,
) -> [u8; RESULT_SIZE] {
    let plans = |reader: &Reader| reader.routes.completed;
    ask_portals(entry, plans, run, invoke, |reader| {
        reader.routes.completed = reader.routes.completed.wrapping_add(1);
    })
    .unwrap_or_else(replan_unavailable)
}

/// Runs a query that only reads the world, but may meet a door whose lock
/// the managed handler decides. A refusal is recorded for `entry`.
pub(super) fn query_portals<T>(
    entry: &'static str,
    run: impl FnMut(&Reader, &PortalCalls) -> Result<T, Unsupported>,
    invoke: impl FnMut(PortalQuery) -> Result<u32, Unsupported>,
) -> Option<T> {
    ask_portals(entry, |_| 0, run, invoke, |_| ())
}

/// Resolve one managed event at a time with READERS released. Each pass
/// starts from the same route, random stream and job timestamp. Managed code
/// that unloaded this world or changed `stamp` ends the call; `end` runs
/// under the lock of the last pass.
fn ask_portals<T>(
    entry: &'static str,
    stamp: impl Fn(&Reader) -> u64,
    mut run: impl FnMut(&Reader, &PortalCalls) -> Result<T, Unsupported>,
    mut invoke: impl FnMut(PortalQuery) -> Result<u32, Unsupported>,
    end: impl FnOnce(&mut Reader),
) -> Option<T> {
    static HISTORY: std::sync::Mutex<LockHistory> = std::sync::Mutex::new(LockHistory::new());
    let mut calls = PortalCalls::new(crate::random::clock_seed()).with_history(&HISTORY);
    let mut owner = None;
    loop {
        let mut readers = super::READERS.lock().ok()?;
        let reader = readers.active.as_mut()?;
        let current = (reader.handle, stamp(reader));
        if owner.is_some_and(|id| id != current) {
            if owner.is_some_and(|(id, _)| id == reader.handle) {
                // Scripts asked about a door planned another route meanwhile.
                refusals::early(reader, entry, "plan.superseded", "");
                super::record_unimplemented_in(reader, entry);
            }
            return None;
        }
        owner = Some(current);
        let result = run(reader, &calls);
        if calls.pending().is_some() {
            // Held since the pass began, so nothing has changed the world.
            let writes = super::READERS.writes();
            drop(readers);
            ask_batch(&mut calls, writes, &mut invoke);
            continue;
        }
        end(reader);
        if calls.finished() {
            if let Some(routing) = &mut reader.routing {
                for lot in calls.disabled() {
                    routing.set_portal_lock(lot, false);
                }
            }
            if let Ok(found) = result {
                return Some(found);
            }
        }
        super::record_unimplemented_in(reader, entry);
        return None;
    }
}

/// Asks the managed handler the questions of a guessed pass, as long as no
/// reader acquisition since `writes`, taken while the pass still held the
/// reader, may have changed the world. Counts, with the native profile's
/// stages, the questions and why the batch ended; a world change is told
/// apart by whether this thread's callbacks or another thread took the
/// reader.
pub(super) fn ask_batch(
    calls: &mut PortalCalls,
    writes: u64,
    mut invoke: impl FnMut(PortalQuery) -> Result<u32, Unsupported>,
) -> Batch {
    let own = CALLBACK_WRITES.with(Cell::get);
    let elsewhere = Cell::new(false);
    let _callback = Callback::enter();
    let batch = calls.answer(
        |query| {
            crate::native_profile::tally("portal.asked");
            invoke(query)
        },
        || {
            let total = super::READERS.writes().wrapping_sub(writes);
            let mine = CALLBACK_WRITES.with(Cell::get).wrapping_sub(own);
            elsewhere.set(total != mine);
            total == 0
        },
    );
    crate::native_profile::tally(match batch.end {
        BatchEnd::Done => "portal.batch.done",
        BatchEnd::Mismatch => "portal.batch.mismatch",
        BatchEnd::Changed if elsewhere.get() => "portal.batch.changed-elsewhere",
        BatchEnd::Changed => "portal.batch.changed",
    });
    batch
}

thread_local! {
    /// Whether this thread is in a managed portal callback of a route.
    static IN_CALLBACK: Cell<bool> = const { Cell::new(false) };
    /// Reader acquisitions this thread's portal callbacks made.
    static CALLBACK_WRITES: Cell<u64> = const { Cell::new(0) };
}

/// Marks a thread's managed portal callbacks until dropped. A route plan
/// nested in a handler restores the outer handler's mark when it ends.
struct Callback {
    outer: bool,
}

impl Callback {
    fn enter() -> Self {
        Self {
            outer: IN_CALLBACK.with(|inside| inside.replace(true)),
        }
    }
}

impl Drop for Callback {
    fn drop(&mut self) {
        IN_CALLBACK.with(|inside| inside.set(self.outer));
    }
}

/// Counts, with the native profile's stages, each reader acquisition
/// that may change the world during a portal callback by its source line,
/// since it makes the next question wait for a new pass.
pub(super) fn note_reader_lock(at: &'static std::panic::Location<'static>) {
    if IN_CALLBACK.try_with(Cell::get).unwrap_or(false) {
        let _ = CALLBACK_WRITES.try_with(|count| count.set(count.get().wrapping_add(1)));
        crate::native_profile::tally_at("portal.reader-lock", at);
    }
}

#[derive(Default)]
struct Counts {
    calls: usize,
    unsupported: usize,
    last_status: u32,
    last_stage: &'static str,
}

struct Trace {
    probe: bool,
    reported: Cell<bool>,
    slots: RefCell<BTreeMap<usize, Counts>>,
}

impl Trace {
    fn new(mode: Option<&str>) -> Option<Self> {
        let probe = match mode? {
            "1" => false,
            "probe" => true,
            _ => return None,
        };
        Some(Self {
            probe,
            reported: Cell::new(false),
            slots: RefCell::default(),
        })
    }

    fn record(&self, slot: usize, attempt: &Attempt) {
        let mut slots = self.slots.borrow_mut();
        let counts = slots.entry(slot).or_default();
        counts.calls += 1;
        counts.unsupported += usize::from(attempt.outcome.is_err());
        counts.last_status = attempt.status();
        counts.last_stage = attempt.stage;
    }

    fn write_slot(&self, out: &mut dyn Write, slot: usize, route: &SavedRoute) -> bool {
        let slots = self.slots.borrow();
        let _ = write!(
            out,
            "ROUTE_SLOT slot={slot} goal={:?} follower={:016X} ",
            route.goal_ordinal(),
            route.follower()
        );
        let _ = route.write_search_inputs(out);
        if let Some(counts) = slots.get(&slot) {
            let _ = writeln!(
                out,
                "calls={} unsupported={} last_status={} stage={}",
                counts.calls, counts.unsupported, counts.last_status, counts.last_stage
            );
            false
        } else {
            let _ = writeln!(out, "calls=0 unsupported=0 stage=not-requested");
            self.probe
        }
    }
}

/// Report before a blocked activation or, on a normal run, at reader release.
/// Uncalled slots can be tested without touching the real route or RNG stream.
/// Fallback counts are part of every run summary, traced or not.
pub(super) fn report_fallbacks(reader: &Reader) {
    let fallbacks = reader.routes.fallbacks.borrow();
    if !fallbacks.is_empty() {
        let _ = writeln!(std::io::stderr(), "ROUTE_FALLBACKS {:?}", *fallbacks);
    }
}

pub(super) fn summarize(reader: &Reader) {
    report_fallbacks(reader);
    let Some(trace) = &reader.routes.trace else {
        return;
    };
    if trace.reported.replace(true) {
        return;
    }
    let package = if trace.probe {
        crate::save_resource_scope::active_package().ok().flatten()
    } else {
        None
    };
    for (slot, payload) in reader.payloads.iter().enumerate() {
        let Some(SavedPayload::Route(route)) = payload else {
            continue;
        };
        let route = route.borrow();
        if !trace.write_slot(&mut std::io::stderr().lock(), slot, &route) {
            continue;
        }
        let follower = follower_pose(&reader.world, &reader.dynamic, route.follower());
        let mut random = reader.routes.random.borrow().clone();
        let attempt = search(
            reader,
            package.as_deref(),
            route.filter_copy(),
            route.goal_ordinal(),
            &mut random,
            None,
            true,
            |search| route.probe(follower, search),
        );
        let _ = writeln!(
            std::io::stderr(),
            "ROUTE_PROBE slot={slot} status={} unsupported={} stage={}{}",
            attempt.status(),
            attempt.outcome.is_err(),
            attempt.stage,
            attempt.plan_trace
        );
    }
}

#[cfg(test)]
pub(super) mod direct_test;

#[cfg(test)]
pub(crate) mod goal_replay;
#[cfg(test)]
pub(crate) mod replay;
#[cfg(test)]
pub(crate) mod speed;

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Uses the existing exclusive reader test; a second mount cannot run concurrently.
    pub(crate) fn check_mounted_search(reader: &mut Reader, handle: u32, target: u64) {
        use oh_formats::save_native::route::{Destination, DestinationShape, RouteGoal};
        let package = crate::route_search::world_lot::tests::lot_package(0.0, [0, 0]);
        let goal = RouteGoal {
            destination_version: 4,
            destinations: vec![Destination {
                tag: 3,
                weight: 1.0,
                score_function_weights: vec![],
                shape: DestinationShape::Lot { lot_id: 1234 },
            }],
            trailing_word: 0,
            trailing_objects: [0; 2],
            trailing_values: Vec::new(),
        };
        let slot = reader.object_handles[&handle];
        let route = crate::saved_routes::tests::fixture(Some(goal.into()));
        let previous = reader.payloads[slot].replace(SavedPayload::Route(Box::new(route).into()));
        let input = Request::ReplanFromPosition([3.0; 3]);
        let calls = PortalCalls::new(23);
        assert_eq!(
            run_plan(reader, None, handle, input, &calls),
            Err(Unsupported)
        );
        assert_eq!(
            run_plan(reader, Some(&package), handle, input, &calls),
            Err(Unsupported)
        );
        reader.routing = Some(crate::saved_world_routing::routing_fixture(7, false));
        // A lot not present in this world is a supported rejection, not a planner failure.
        let bytes = run_plan(reader, Some(&package), handle, input, &calls).unwrap();
        assert_eq!(bytes, crate::route_plan::result_with_status(10));
        for request in [Request::Plan, Request::Replan] {
            let bytes = run_plan(reader, Some(&package), handle, request, &calls).unwrap();
            assert_eq!(bytes, crate::route_plan::result_with_status(5));
        }
        assert_eq!(
            run_plan(reader, Some(&package), u32::MAX, input, &calls),
            Err(Unsupported)
        );
        assert_eq!(
            run_plan(reader, Some(&package), 0, Request::Plan, &calls),
            Err(Unsupported)
        );
        let goal = RouteGoal {
            destination_version: 4,
            destinations: Vec::new(),
            trailing_word: 0,
            trailing_objects: [7, 0],
            trailing_values: vec![],
        };
        let original = GoalLocation::from_goal(&goal);
        let moved = GoalLocation::from_goal(&RouteGoal {
            destination_version: 4,
            destinations: Vec::new(),
            trailing_word: 0,
            trailing_objects: [99, 0],
            trailing_values: vec![f32::from_bits(u32::MAX)],
        });
        let check = |calls: Option<&PortalCalls>, expected: &GoalLocation| {
            let result = search(
                reader,
                Some(&package),
                RouteFilter::default(),
                Some(17),
                &mut NativeRandom::new(1),
                calls,
                false,
                |search| {
                    assert_eq!(&search.world.goal_location(&goal, None)?, expected);
                    assert_eq!(search.world.goal_location(&goal, Some(target))?, moved);
                    assert_eq!(search.world.goal_location(&goal, Some(u64::MAX))?, moved);
                    Ok(crate::route_plan::result_with_status(10))
                },
            );
            assert!(result.outcome.is_ok());
        };
        check(None, &original);
        let pending = PortalCalls::new(1);
        let _ = pending.query(PortalQuery {
            lot: 99,
            router: 4,
            owner: 7,
            from: 1,
            to: 2,
            initially_locked: true,
        });
        check(Some(&pending), &original);
        check(Some(&calls), &original);
        check(None, &moved);
        reader.routes.goal_locations.get_mut().remove(&17);
        check_guessed_plans(reader, handle);
        super::direct_test::check(reader, handle, target);
        reader.routing = None;
        reader.payloads[slot] = previous;
    }

    /// A plan made with guesses is the answer once every guess proved right
    /// and nobody took the reader meanwhile. Else the pass runs again, which
    /// is refused here without a package.
    fn check_guessed_plans(reader: &Reader, handle: u32) {
        let door = PortalQuery {
            lot: 6,
            router: 2,
            owner: 17,
            from: 11,
            to: 9,
            initially_locked: true,
        };
        let moved = GoalLocation::from_goal(&oh_formats::save_native::route::RouteGoal {
            destination_version: 4,
            destinations: Vec::new(),
            trailing_word: 0,
            trailing_objects: [99, 0],
            trailing_values: Vec::new(),
        });
        let planned = crate::route_plan::result_with_status(16);
        // The answers of the scripts, the reader acquisitions after the pass
        // with that of the next one, and whether the plan is kept.
        for (first, second, acquired, kept) in [
            (1, 1, 1, true),
            (1, 1, 2, false),
            (1, 2, 1, false),
            (2, 1, 1, false),
        ] {
            let mut calls = PortalCalls::new(1);
            let disabled = |calls: &mut PortalCalls| calls.disabled().collect::<Vec<_>>();
            assert_eq!(calls.query(door), Ok(1));
            assert_eq!(calls.query(door), Ok(1));
            let plan = || {
                let Some(Some(SavedPayload::Route(route))) =
                    reader.payloads.get(reader.object_handles[&handle])
                else {
                    unreachable!("a route");
                };
                GuessedPlan {
                    route: route.borrow().snapshot(),
                    random: NativeRandom::new(77),
                    attempt: Attempt {
                        outcome: Ok(planned),
                        goal: Some((17, moved.clone())),
                        ..Attempt::unavailable("kept")
                    },
                }
            };
            let random = reader.routes.random.borrow().clone();
            let writes = super::super::READERS.writes();
            calls.keep(plan(), writes.wrapping_sub(acquired));
            let mut answers = [first, second].into_iter();
            calls.answer(|_| Ok(answers.next().unwrap()), || true);
            let outcome = run_plan(reader, None, handle, Request::Plan, &calls);
            assert_eq!(outcome.ok(), kept.then_some(planned));
            assert_eq!(calls.finished(), kept);
            assert!(disabled(&mut calls).is_empty());
            let goal = reader.routes.goal_locations.borrow_mut().remove(&17);
            assert_eq!(goal, kept.then(|| moved.clone()));
            let used = reader.routes.random.replace(random);
            assert_eq!(
                format!("{used:?}") == format!("{:?}", NativeRandom::new(77)),
                kept
            );

            // A guess outside the states stops its pass, which is no plan.
            let mut calls = PortalCalls::new(1);
            assert_eq!(calls.query(door), Ok(1));
            calls.answer(|_| Ok(0), || true);
            assert_eq!(calls.query(door), Ok(0));
            assert!(calls.query(door).is_err());
            calls.keep(plan(), writes.wrapping_sub(1));
            calls.answer(|_| Ok(0), || true);
            assert!(calls.confirmed(writes).is_none());
        }
    }

    /// Uses the active reader from the exclusive mount test.
    pub(crate) fn check_reentrant_portal_event(handle: u32) {
        let query = PortalQuery {
            lot: 6,
            router: 2,
            owner: 17,
            from: 11,
            to: 9,
            initially_locked: true,
        };
        let reverse = PortalQuery {
            from: query.to,
            to: query.from,
            ..query
        };
        let mut seen = Vec::new();
        let mut timestamps = Vec::new();
        let result = dispatch(
            "Route_Replan",
            |_, calls| {
                timestamps.push(calls.timestamp);
                // A pass that guesses an answer is discarded.
                let answers = [calls.query(query)?, calls.query(reverse)?];
                if calls.finished() {
                    assert_eq!(answers, [1, 3]);
                }
                Ok(crate::route_plan::result_with_status(16))
            },
            |request| {
                // Managed code may immediately issue another native route read.
                assert!(super::super::READERS.try_lock().is_ok());
                assert_eq!(
                    super::super::with_route(handle, |route| route.meta_type()),
                    Some(0)
                );
                seen.push(request);
                Ok(if request == query { 1 } else { 3 })
            },
        );
        assert_eq!(seen, [query, reverse]);
        assert_eq!(timestamps, [timestamps[0]; 3]);
        assert_eq!(result, crate::route_plan::result_with_status(16));
    }

    /// Uses the active reader from the exclusive mount test. A query without
    /// a route is no plan, so a plan that waits for its handler goes on.
    pub(crate) fn check_portal_query() {
        let door = PortalQuery {
            lot: 6,
            router: 0,
            owner: 17,
            from: 1,
            to: 2,
            initially_locked: false,
        };
        let state = || {
            let mut readers = super::super::READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let refused = reader.unimplemented.remove("R106 query test");
            (reader.routes.completed, refused)
        };
        let before = state();
        let ask = |answer| {
            query_portals(
                "R106 query test",
                |_, calls| calls.query(door),
                |request| {
                    assert_eq!(request, door);
                    assert!(super::super::READERS.try_lock().is_ok());
                    answer
                },
            )
        };
        assert_eq!(ask(Ok(3)), Some(3));
        assert_eq!(state(), before);
        assert_eq!(ask(Err(Unsupported)), None);
        assert_eq!(state(), (before.0, Some(1)));
    }

    /// Uses the active reader from the exclusive mount test. A world change
    /// after a pass, by a thread that waited for the reader during it or by
    /// the handler itself, ends the batch: the guessed second question is
    /// never asked unless a new pass asks it again.
    pub(crate) fn check_batch_stops_on_a_world_change(guid: u64) {
        // The natives the game's lock handler calls per question only read.
        let writes = super::super::READERS.writes();
        super::super::get_task(guid, 0);
        super::super::parent_id(guid);
        // So does a worker of the renderer that asks for a model meanwhile.
        super::super::sim_frame(6);
        super::super::portrait_sims(&[guid]);
        // And the window, which asks for the bounds of its camera every frame.
        let view = crate::saved_camera::SavedCameraView::default();
        super::super::ambience::openhood_camera_bounds_v2(Some(&view), Some(&mut <_>::default()));
        assert_eq!(super::super::READERS.writes(), writes);
        const KEY: &str = "R20 batch test";
        let first = PortalQuery {
            lot: 6,
            router: 3,
            owner: 41,
            from: 1,
            to: 2,
            initially_locked: false,
        };
        let second = |edits: usize| PortalQuery {
            owner: 100 + edits as u64,
            ..first
        };
        let edits = |reader: &Reader| reader.unimplemented.get(KEY).copied().unwrap_or(0);
        let edit = || {
            let mut readers = super::super::READERS.lock().unwrap();
            *readers
                .active
                .as_mut()
                .unwrap()
                .unimplemented
                .entry(KEY)
                .or_default() += 1;
        };
        // Answer every question with the pass's own guess, so only a world
        // change can end a batch.
        let waiter = RefCell::new(None);
        let run = |guessed: &RefCell<Vec<(PortalQuery, u32)>>,
                   reader: &Reader,
                   calls: &PortalCalls,
                   wait: bool| {
            let questions = [first, second(edits(reader))];
            for question in questions {
                let answer = calls.query(question)?;
                guessed.borrow_mut().push((question, answer));
            }
            if wait && edits(reader) == 0 {
                let (started, ready) = std::sync::mpsc::channel();
                *waiter.borrow_mut() = Some(std::thread::spawn(move || {
                    started.send(()).unwrap();
                    edit();
                }));
                ready.recv().unwrap();
                // Let the thread block on the reader this pass holds.
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Ok(crate::route_plan::result_with_status(16))
        };
        let answer = |guessed: &RefCell<Vec<(PortalQuery, u32)>>, query| {
            let guessed = guessed.borrow();
            let &(_, value) = guessed.iter().rev().find(|(q, _)| *q == query).unwrap();
            Ok(value)
        };

        // A writer that waited during the pass changes the world first.
        let guessed = RefCell::new(Vec::new());
        let mut seen = Vec::new();
        let result = dispatch(
            "Route_Replan",
            |reader, calls| run(&guessed, reader, calls, true),
            |query| {
                if let Some(thread) = waiter.borrow_mut().take() {
                    thread.join().unwrap();
                }
                seen.push(query);
                answer(&guessed, query)
            },
        );
        assert_eq!(result, crate::route_plan::result_with_status(16));
        assert_eq!(seen, [first, second(1)]);

        // The handler changes the world itself.
        let guessed = RefCell::new(Vec::new());
        let mut seen = Vec::new();
        let result = dispatch(
            "Route_Replan",
            |reader, calls| run(&guessed, reader, calls, false),
            |query| {
                if query == first {
                    edit();
                }
                seen.push(query);
                answer(&guessed, query)
            },
        );
        assert_eq!(result, crate::route_plan::result_with_status(16));
        assert_eq!(seen, [first, second(2)]);
        let mut readers = super::super::READERS.lock().unwrap();
        readers.active.as_mut().unwrap().unimplemented.remove(KEY);
    }

    #[test]
    fn a_nested_callback_keeps_the_outer_mark() {
        let inside = || IN_CALLBACK.with(Cell::get);
        let outer = Callback::enter();
        {
            let _nested = Callback::enter();
            assert!(inside());
        }
        assert!(inside());
        drop(outer);
        assert!(!inside());
    }

    #[test]
    fn diagnostics_distinguish_native_rejections_from_unsupported_calls_and_probes() {
        let route = crate::saved_routes::tests::fixture(None);
        let mut out = Vec::new();
        assert!(Trace::new(None).is_none());
        let normal = Trace::new(Some("1")).unwrap();
        assert!(!normal.write_slot(&mut out, 2, &route));
        let trace = Trace::new(Some("probe")).unwrap();
        for slot in [3, 7] {
            trace.record(
                slot,
                &Attempt {
                    outcome: Ok(replan_unavailable()),
                    stage: "start.level",
                    plan_trace: String::new(),
                    unreadable: None,
                    goal: None,
                },
            );
        }
        trace.record(7, &Attempt::unavailable("goal.filter"));
        out.clear();
        let pending: Vec<_> = (0..19)
            .filter(|&slot| trace.write_slot(&mut out, slot, &route))
            .collect();
        assert_eq!(pending.len(), 17);
        assert!(!pending.contains(&3) && !pending.contains(&7));
        let report = String::from_utf8(out).unwrap();
        let rows: Vec<_> = report.lines().collect();
        assert_eq!(rows.len(), 19);
        assert!(rows[2].contains("options=0000000000000010,0000000000000080 path_type=00000000"));
        assert!(rows[2].contains("stage=not-requested"));
        assert!(rows[3].contains("calls=1 unsupported=0 last_status=2"));
        assert!(rows[7].contains("calls=2 unsupported=1 last_status=2 stage=goal.filter"));
    }
}
