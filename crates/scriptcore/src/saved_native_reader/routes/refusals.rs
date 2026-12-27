//! One line for every cause that leaves a route plan without an answer.
//!
//! The line does not depend on `OPENHOOD_ROUTE_TRACE`. A refused search is
//! repeated once with the trace of the search world to learn its details, so
//! a plan that is answered pays nothing.

use std::fmt::Write as _;

use oh_formats::save_native::route::{DestinationShape, RouteGoal};

use super::{follower_pose, Attempt, Reader, Request, SavedRoute};

/// How often each cause ended a plan of each entry.
#[derive(Default)]
pub(super) struct Refusals(std::collections::BTreeMap<(&'static str, &'static str), Cause>);

#[derive(Default)]
struct Cause {
    count: u32,
    /// The owners of unreadable shapes that a line has named.
    owners: Vec<u64>,
}

impl Refusals {
    /// The first calls of one cause are written one by one.
    const FIRST: u32 = 8;
    /// So many owners of unreadable shapes get a line of their own.
    const OWNERS: usize = 32;

    /// Counts a refusal. The count comes back when its line is due: for the
    /// first calls of a cause, then each time their number has doubled, and
    /// for the first call that the unreadable shape of a further `owner` ends.
    pub(super) fn count(
        &mut self,
        entry: &'static str,
        stage: &'static str,
        owner: Option<u64>,
    ) -> Option<u32> {
        let cause = self.0.entry((entry, stage)).or_default();
        cause.count = cause.count.saturating_add(1);
        let count = cause.count;
        let further = owner
            .filter(|owner| cause.owners.len() < Self::OWNERS && !cause.owners.contains(owner));
        cause.owners.extend(further);
        (further.is_some() || count <= Self::FIRST || count.is_power_of_two()).then_some(count)
    }

    #[cfg(test)]
    pub(super) fn total(&self) -> usize {
        self.0.values().map(|cause| cause.count as usize).sum()
    }
}

/// Writes the line of a refusal that ended before a search.
pub(super) fn early(reader: &Reader, entry: &'static str, stage: &'static str, details: &str) {
    let count = reader
        .routes
        .refusals
        .borrow_mut()
        .count(entry, stage, None);
    if let Some(count) = count {
        write(format!(
            "ROUTE_REFUSED entry={entry} count={count} stage={stage}{details}"
        ));
    }
}

pub(super) fn write(line: String) {
    eprintln!("{line}");
    #[cfg(test)]
    tests::LINES.with(|lines| lines.borrow_mut().push(line));
}

/// The line of a refused search without the fields of the search's trace.
pub(super) fn line(
    reader: &Reader,
    request: Request,
    route: &SavedRoute,
    stage: &str,
    count: u32,
) -> String {
    let mut line = format!(
        "ROUTE_REFUSED entry={} count={count} stage={stage} follower={:016X} start=",
        request.entry(),
        route.follower()
    );
    let start = match request {
        Request::PlanFromPoint(point) | Request::ReplanFromPosition(point) => Ok(Some(point)),
        Request::Plan | Request::Replan => {
            follower_pose(&reader.world, &reader.dynamic, route.follower())
                .map(|pose| pose.map(|pose| pose.position))
        }
    };
    let _ = match start {
        Ok(Some([x, y, z])) => write!(line, "{x},{y},{z}"),
        Ok(None) => write!(line, "none"),
        Err(_) => write!(line, "unknown"),
    };
    let _ = write!(line, " goal_lot=");
    let _ = match route.persisted().1.and_then(|goal| goal_lot(reader, goal)) {
        Some(lot) => write!(line, "{lot:016X}"),
        None => write!(line, "none"),
    };
    line.push(' ');
    let mut inputs = Vec::new();
    let _ = route.write_search_inputs(&mut inputs);
    line.push_str(String::from_utf8_lossy(&inputs).trim_end());
    line
}

/// The lot of the first destination: the one it names, or the one under its
/// object or point. The road and an unreadable lot give `None`.
fn goal_lot(reader: &Reader, goal: &RouteGoal) -> Option<u64> {
    let object = |guid| reader.world.transform_pose(guid).map(|pose| pose.position);
    let position = match &goal.destinations.first()?.shape {
        DestinationShape::Lot { lot_id } => return Some(*lot_id),
        DestinationShape::Point { position, .. } => *position,
        DestinationShape::Radial {
            target_id,
            center_point,
            ..
        } => object(*target_id).unwrap_or(*center_point),
        DestinationShape::SlotArray { object_fields, .. } => object(object_fields[1])?,
    };
    let extents = reader.routing.as_ref()?.extents;
    let found = reader.routes.cache.movement_location(extents, position);
    Some(found.ok()??.lot)
}

/// What is known about an owner whose shape could not be read.
pub(super) fn lost_shape(reader: &Reader, owner: u64) -> String {
    let mut fields = String::new();
    let handle = reader.world.handle_for_guid(owner);
    if let Some(key) = handle.and_then(|handle| reader.world.get(handle)?.catalog) {
        let _ = write!(fields, " shape_catalog={}", key.instance);
    }
    if let Some(pose) = reader.world.transform_pose(owner) {
        let [x, y, z] = pose.position;
        let _ = write!(fields, " shape_at={x},{y},{z}");
    }
    let routing = reader.routing.as_ref();
    if let Some(place) = routing.and_then(|routing| routing.blockers.lost_at(owner)) {
        let _ = write!(fields, " shape_lost={place}");
    }
    fields
}

/// What the repeated search says about the refusal of the first one.
pub(super) fn repeated(first: &Attempt, second: &Attempt) -> String {
    let mut fields = second.plan_trace.clone();
    if second.outcome.is_ok() {
        fields.push_str(" repeat=answered");
    } else if second.stage != first.stage {
        let _ = write!(fields, " repeat={}", second.stage);
    }
    fields
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::route_search::world_callbacks::PortalCalls;

    thread_local! {
        /// The lines of this test since the last look.
        pub(super) static LINES: std::cell::RefCell<Vec<String>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    pub(in super::super) fn take() -> Vec<String> {
        LINES.take()
    }

    #[test]
    fn a_cause_writes_its_first_calls_and_then_each_doubling() {
        let mut refusals = Refusals::default();
        let mut due = |entry, stage, calls| {
            (0..calls)
                .filter_map(|_| refusals.count(entry, stage, None))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            due("Route_Plan", "path.segment", 1000),
            [1, 2, 3, 4, 5, 6, 7, 8, 16, 32, 64, 128, 256, 512]
        );
        // Another cause and another entry have their own first calls.
        assert_eq!(due("Route_Plan", "path.graph", 1), [1]);
        assert_eq!(due("Route_Replan", "path.segment", 1), [1]);
    }

    #[test]
    fn a_further_unreadable_owner_has_a_line_of_its_own() {
        let mut refusals = Refusals::default();
        let mut due = |owner| refusals.count("Route_Plan", "path.segment", Some(owner));
        assert_eq!((0..100).filter_map(|_| due(1)).count(), 11);
        assert_eq!(due(2), Some(101));
        assert_eq!(due(2), None);
        // Their number is limited too.
        assert_eq!((3..100).filter_map(due).count(), 30);
    }

    /// The route of the mounted test while an object nobody can place has lost
    /// its shape.
    pub(in super::super) fn mounted(
        reader: &mut Reader,
        package: &oh_dbpf::Package,
        handle: u32,
        follower: u64,
    ) {
        let slot = reader.object_handles[&handle];
        const LOST: u64 = 0x63;
        let routing = reader.routing.as_mut().unwrap();
        routing.blockers.invalidate(LOST, |_, _, _| {});
        let site = line!() - 1;
        let request = Request::PlanFromPoint([3., 41., 1.]);
        let plan = |reader: &Reader, request| {
            super::super::run_plan(reader, Some(package), handle, request, &PortalCalls::new(5))
        };
        // What a refused plan leaves behind: the route, its goal, the stream.
        let state = |reader: &Reader| {
            let Some(super::super::SavedPayload::Route(route)) = &reader.payloads[slot] else {
                unreachable!()
            };
            let mut inputs = Vec::new();
            let route = route.borrow();
            route.write_search_inputs(&mut inputs).unwrap();
            format!(
                "{:?} {:?} {:?} {:?} {:?}",
                String::from_utf8(inputs),
                route.persisted(),
                route.plan_state(),
                reader.routes.goal_locations.borrow(),
                reader.routes.random.borrow()
            )
        };
        let before = {
            let Some(super::super::SavedPayload::Route(route)) = &reader.payloads[slot] else {
                unreachable!()
            };
            route.borrow().snapshot()
        };
        reader.routes.refusals.take();
        take();
        // With a trace the search runs once, so its state is the reference.
        let trace = super::super::Trace::new(Some("1"));
        let untraced = std::mem::replace(&mut reader.routes.trace, trace);
        assert!(plan(reader, request).is_err());
        let once = state(reader);
        reader.routes.trace = untraced;
        let traced = take();
        let Some(super::super::SavedPayload::Route(route)) = &reader.payloads[slot] else {
            unreachable!()
        };
        route.borrow_mut().restore(before.clone());

        assert!(plan(reader, request).is_err());
        assert_eq!(state(reader), once);
        let lines = take();
        let [line] = &lines[..] else {
            panic!("{lines:?}");
        };
        let start = format!(
            "ROUTE_REFUSED entry=Route_PlanFromPoint count=2 stage=path.segment \
             follower={follower:016X} start=3,41,1 goal_lot="
        );
        assert!(line.starts_with(&start), "{line}");
        // The details come from the second search and equal those of a trace.
        assert!(
            line.contains(" plan_start=3,1,0 plan_goal=4,1,0 "),
            "{line}"
        );
        let lost = format!(
            " unreadable_shape=0000000000000063 \
             shape_lost=saved_native_reader/routes/refusals.rs:{site}"
        );
        assert!(line.ends_with(&lost), "{line}");
        assert_eq!(*line, traced[0].replace("count=1", "count=2"));

        // An unknown handle has no route to describe.
        let package = Some(package);
        let calls = PortalCalls::new(5);
        assert!(super::super::run_plan(reader, package, 7, Request::Plan, &calls).is_err());
        assert_eq!(
            take(),
            ["ROUTE_REFUSED entry=Route_Plan count=1 stage=handle handle=00000007 payload=unknown"]
        );

        // An answered plan writes nothing.
        let routing = reader.routing.as_mut().unwrap();
        routing.blockers.resolved(LOST);
        assert!(plan(reader, request).is_ok());
        assert!(take().is_empty());
        let Some(super::super::SavedPayload::Route(route)) = &reader.payloads[slot] else {
            unreachable!()
        };
        route.borrow_mut().restore(before);
        reader.routes.refusals.take();
    }
}
