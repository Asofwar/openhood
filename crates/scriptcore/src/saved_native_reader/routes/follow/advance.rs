//! Drive the route controllers once per simulated interval. No script callback
//! runs while the reader or a payload borrow is held.

use super::{
    motion::{Motion, Progress},
    placement,
    route_animation::{self, Ask},
    segments, Body, Follower, Reader, RoutingPath, SavedPayload, Unsupported, READERS,
};
use crate::{
    route_event_bridge::{Event, Question},
    saved_native_reader::{
        camera, location_events, record_unimplemented_in, sacs::deliver_clip_event,
    },
    saved_routes::progress::Notice,
    saved_sacs::{ClipAction, ClipEvent},
};
use oh_world::native_objects::{rotate_vector, NativeTransform};
use std::{collections::BTreeMap, io::Write};

#[cfg(test)]
pub(in crate::saved_native_reader) mod tests;

#[derive(Default)]
pub(in crate::saved_native_reader) struct TravelClock {
    interval: f32,
    elapsed: f32,
}

impl TravelClock {
    fn due(&mut self, seconds: f32, speed: f32) -> bool {
        if self.interval <= 0. || speed == 0. {
            return false;
        }
        self.elapsed += seconds;
        if self.elapsed > self.interval {
            self.elapsed -= self.interval;
            return true;
        }
        false
    }
}

pub(crate) fn set_travel_interval(guid: u64, interval: f32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
        .is_some_and(|o| o.spatial.steering)
    {
        reader.routes.intervals.insert(
            guid,
            TravelClock {
                interval,
                elapsed: 0.,
            },
        );
    }
}

pub(super) struct Segments {
    announced: bool,
    completed: Option<u32>,
}

impl Segments {
    pub(super) fn new(announced: bool, completed: Option<u32>) -> Self {
        Self {
            announced,
            completed,
        }
    }

    fn changes(
        &self,
        path: &RoutingPath,
        index: usize,
        simple: bool,
    ) -> Result<Vec<[u32; 2]>, Unsupported> {
        if !path.interests.is_empty() {
            return Err(Unsupported);
        }
        let segment = path.nodes.get(index).ok_or(Unsupported)?.segment;
        let last = index + 1 == path.nodes.len();
        let limit = segment
            .checked_add(u32::from(simple && last))
            .ok_or(Unsupported)?;
        let mut changes = Vec::new();
        if !self.announced && self.completed.is_none() {
            changes.push([u32::MAX, 0]);
        }
        let start = self.completed.map_or(0, |s| s.saturating_add(1));
        for from in start..limit {
            changes.push([from, if last { u32::MAX } else { from + 1 }]);
        }
        Ok(changes)
    }

    fn accept(&mut self, from: u32) {
        if from == u32::MAX {
            self.announced = true;
        } else {
            self.completed = Some(from);
        }
    }
}

/// Failure lines are printed under either the route or the query trace.
pub(in crate::saved_native_reader) fn fail_traced(reader: &Reader) -> bool {
    reader.routes.trace.is_some() || std::env::var_os("OPENHOOD_QUERY_TRACE").is_some()
}

/// The step of a follower's frame that could not be evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Failure {
    stage: &'static str,
}

/// Delivery of an event already taken from the follower; it cannot be retried.
const DELIVER: &str = "deliver";

/// Stages that always run after an event of the frame was sent: accepting a
/// sent segment, and the arrival that follows the step's notices.
const AFTER_SEND: [&str; 3] = [DELIVER, "segment", "arrival"];

impl Failure {
    fn at(stage: &'static str) -> Self {
        Self { stage }
    }
}

impl From<Unsupported> for Failure {
    fn from(_: Unsupported) -> Self {
        Self::at("advance")
    }
}

fn at<T>(stage: &'static str, result: Result<T, Unsupported>) -> Result<T, Failure> {
    result.map_err(|_| Failure::at(stage))
}

/// A Sim keeps or falls back to a body when the camera test or the new body
/// fails. This is an engine fallback, not documented game behaviour: it is
/// counted for the run summary and the trace line names the stage.
pub(super) fn fallback(reader: &Reader, guid: u64, stage: &'static str, outcome: &str) {
    reader.routes.count_fallback(stage);
    if fail_traced(reader) {
        let _ = writeln!(
            std::io::stderr(),
            "ROUTE_FAIL follower={guid:016X} stage={stage} {outcome}"
        );
    }
}

pub(super) fn transform(reader: &Reader, guid: u64) -> Result<NativeTransform, Unsupported> {
    reader
        .world
        .current_rigid_transform(guid)
        .ok_or(Unsupported)
}

/// Steering outlives the route payload's active bit during a stop
/// callback. Resolve the controller and the current object transform
/// under one reader guard, without advancing or projecting the path.
pub(crate) fn routing_motion(guid: u64) -> Option<[[f32; 3]; 2]> {
    if guid == 0 {
        return None;
    }
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let actor = reader.routes.followers.get(&guid)?;
    reader.world.vehicle_route_settings(guid)?;
    Some([
        transform(reader, guid).ok()?.position,
        actor.motion.velocity(),
    ])
}

fn blocked(reader: &Reader, guid: u64) -> Result<bool, Unsupported> {
    let actor = &reader.routes.followers[&guid];
    if !matches!(actor.body, Body::Simple | Body::Animated | Body::Paddleboat) {
        return Ok(false);
    }
    let Some(SavedPayload::Route(route)) = reader.payloads.get(actor.slot).and_then(Option::as_ref)
    else {
        return Err(Unsupported);
    };
    let route = route.try_borrow().map_err(|_| Unsupported)?;
    super::super::obstruction::near_end(
        reader,
        guid,
        actor.motion.reference(transform(reader, guid)?),
        actor.paths.get(actor.index..).ok_or(Unsupported)?,
        actor.motion.distance(),
        &route,
        actor.animation.age_species(),
    )
}

fn publish_distance(
    payloads: &mut [Option<SavedPayload>],
    actor: &Follower,
    distance: f32,
) -> Result<(), Unsupported> {
    let Some(SavedPayload::Route(route)) = payloads.get_mut(actor.slot).and_then(Option::as_mut)
    else {
        return Err(Unsupported);
    };
    route
        .get_mut()
        .publish_distance(&actor.paths, actor.index, distance, actor.motion.cursor);
    Ok(())
}

fn trace_visibility(
    reader: &Reader,
    guid: u64,
    actor: &Follower,
    visible: Result<bool, Unsupported>,
) {
    let tracks = reader.components.get(&guid).and_then(|c| c.samples());
    let samples = tracks
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|s| {
            format!(
                "{}:{:08X}:{:016X}@{}",
                s.priority, s.clip_group, s.clip_instance, s.seconds
            )
        })
        .collect::<Vec<_>>();
    let _ = writeln!(
        std::io::stderr(),
        "ROUTE_VISIBILITY slot={} follower={guid:016X} body={:?} visible={visible:?} speed={} distance={} tracks=[{}]",
        actor.slot, actor.body, actor.animation.speed, actor.motion.distance(), samples.join(",")
    );
}

fn refresh_visibility(reader: &mut Reader, guid: u64) -> Result<(), Unsupported> {
    if !reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
        .is_some_and(|object| object.spatial.steering_kind == 1)
    {
        return Ok(());
    }
    let actor = &reader.routes.followers[&guid];
    let visible = camera::steering_visible(reader, guid);
    if reader.routes.trace.is_some() {
        trace_visibility(reader, guid, actor, visible);
    }
    let Ok(visible) = visible else {
        let kept = format!("kept={:?}", actor.body);
        fallback(reader, guid, "visibility-camera", &kept);
        return Ok(());
    };
    let next = Body::select(1, visible);
    if next == actor.body {
        return Ok(());
    }
    let mut animation = actor.animation.clone();
    let (motion, animation) = if next == Body::Animated {
        let shown = (|| {
            animation.enable_animated(actor.flags)?;
            let path = actor.paths.get(actor.index).ok_or(Unsupported)?;
            let mut motion = actor.motion.show(
                &animation,
                actor.options,
                path,
                transform(reader, guid)?.position,
            )?;
            motion.setup(reader, guid)?;
            Ok::<_, Unsupported>(motion)
        })();
        let Ok(motion) = shown else {
            let kept = format!("kept={:?}", actor.body);
            fallback(reader, guid, "visibility-show", &kept);
            return Ok(());
        };
        (motion, animation)
    } else {
        let mut motion = actor
            .motion
            .hide(&animation, actor.options, actor.stop.mode.is_none());
        motion.setup(reader, guid)?;
        (motion, animation)
    };
    let actor = reader.routes.followers.get_mut(&guid).ok_or(Unsupported)?;
    actor.body = next;
    actor.motion = motion;
    actor.animation = animation;
    if next == Body::Animated {
        if let Some(settings) = reader.world.vehicle_route_settings(guid) {
            let group = settings.group.clone();
            super::companions::configure(reader, &group);
        }
    }
    route_animation::set_body(reader, guid, next == Body::Simple);
    Ok(())
}

fn changes(reader: &mut Reader, guid: u64, seconds: f32) -> Result<Vec<[u32; 2]>, Unsupported> {
    let actor = &reader.routes.followers[&guid];
    let path = actor.paths.get(actor.index).ok_or(Unsupported)?;
    let simple = actor.body == Body::Simple;
    let mut controller = actor.motion.clone();
    controller.refresh_clearance(reader, guid);
    // Only a simple controller derives its index from the current pose.
    // Keep the body untouched until all callbacks have had a chance to stop it.
    let index = if simple {
        let pose = transform(reader, guid)?;
        let progress =
            controller.step(path, seconds, actor.stop.mode, pose.position, pose.rotation)?;
        publish_distance(&mut reader.payloads, actor, progress.distance)?;
        progress.projected.ok_or(Unsupported)?
    } else {
        controller.controller_index(path)?
    };
    actor.segments.changes(path, index, simple)
}

/// Native calls refused so far, by entry. A script that met one while it
/// answered took the refusal for a "no", so its own "no" says nothing about
/// the world.
fn refused_calls(reader: &Reader) -> BTreeMap<&'static str, usize> {
    (*reader.unimplemented).clone()
}

/// The first entry refused since `before` was taken.
fn refused_since(reader: &Reader, before: &BTreeMap<&'static str, usize>) -> Option<&'static str> {
    let mut calls = reader.unimplemented.iter();
    calls
        .find(|&(entry, count)| before.get(entry) != Some(count))
        .map(|(&entry, _)| entry)
}

enum Advanced {
    /// Nothing has changed yet: the scripts must be asked first.
    Asked(Ask, Question),
    Moved(Progress, Option<Notice>, bool, Vec<ClipEvent>),
}

/// Describe the last movement of `motion` to the scripts.
fn question(
    reader: &Reader,
    guid: u64,
    motion: &Motion,
    ask: Ask,
    facing: [f32; 4],
) -> Result<Question, Unsupported> {
    let actor = &reader.routes.followers[&guid];
    let path = actor.paths.get(actor.index).ok_or(Unsupported)?;
    let (position, rotation) = match ask {
        Ask::OffPath => return Ok(Question::OffPath { follower: guid }),
        Ask::Turn => (path.end_point().ok_or(Unsupported)?, path.rotation),
        Ask::Step => (motion.goal(path)?, facing),
    };
    let Some(SavedPayload::Route(route)) = reader.payloads.get(actor.slot).and_then(Option::as_ref)
    else {
        return Err(Unsupported);
    };
    let route = route.try_borrow().map_err(|_| Unsupported)?;
    let (target, ignored) = route.turn_exclusions();
    Ok(Question::Turn {
        follower: guid,
        target,
        position,
        rotation,
        ignored,
        whole: ask == Ask::Step,
    })
}

fn advance(reader: &mut Reader, guid: u64, seconds: f32, time: u64) -> Result<Advanced, Failure> {
    let old = transform(reader, guid)?;
    let actor = &reader.routes.followers[&guid];
    let path = actor.paths.get(actor.index).ok_or(Unsupported)?;
    let mut motion = actor.motion.clone();
    motion.refresh_clearance(reader, guid);
    let owned = reader
        .components
        .get_mut(&guid)
        .and_then(|c| c.animation_mut())
        .is_some_and(|tracks| tracks.owns_route(actor.run));
    motion.reconcile(owned);
    if actor.body != Body::Simple {
        motion.controller_index(path)?;
    }
    let step = motion.step(path, seconds, actor.stop.mode, old.position, old.rotation);
    let p = at("step", step)?;
    if let Some(ask) = motion.question() {
        if ask == Ask::OffPath && reader.routes.trace.is_some() {
            let distance = motion
                .goal(path)
                .map(|[x, _, z]| (x - old.position[0]).hypot(z - old.position[2]));
            let _ = writeln!(
                std::io::stderr(),
                "ROUTE_OFF_PATH follower={guid:016X} distance={distance:?}"
            );
        }
        let question = question(reader, guid, &motion, ask, old.rotation);
        return Ok(Advanced::Asked(ask, at("question", question)?));
    }
    // Every lookup that can refuse the step comes before the object moves,
    // so a retried step starts from the same pose.
    let samples = motion.take_samples();
    let events = motion.take_events().into_iter();
    let events = events
        .map(|(member, action)| ClipEvent {
            object: member.unwrap_or(guid),
            action,
        })
        .collect();
    let animated = reader
        .components
        .get(&guid)
        .is_some_and(|c| c.has_animation_component());
    let routed = matches!(
        reader.payloads.get(actor.slot).and_then(Option::as_ref),
        Some(SavedPayload::Route(_))
    );
    if (samples.is_some() && !animated) || !routed {
        return Err(Unsupported.into());
    }
    let applied = placement::apply(reader, guid, p.position, p.rotation);
    let lost = at("placement", applied)?;
    if let Some(clock) = motion.rail_clock() {
        reader
            .world
            .save_rail_clock(guid, (!p.finished).then_some(clock));
    }
    let actor = reader.routes.followers.get_mut(&guid).ok_or(Unsupported)?;
    if let Some(samples) = samples {
        if reader.routes.trace.is_some() {
            if let Some(track) = motion.timeline().and_then(|line| line.trace()) {
                let _ = writeln!(
                    std::io::stderr(),
                    "ROUTE_TRACK slot={} follower={guid:016X} body={:?} phase={} clock={} duration={} mirror={} clip_mirrors={:?} rate={} gain={}",
                    actor.slot, actor.body, track.phase, track.clock, track.duration, track.mirror,
                    track.constituents, track.rate, track.gain
                );
            }
        }
        reader
            .components
            .get_mut(&guid)
            .and_then(|c| c.animation_mut())
            .ok_or(Unsupported)?
            .route_samples(actor.run, &samples);
        if let Some(line) = motion.timeline() {
            for (id, pose) in line.group_poses() {
                if let Some(tracks) = reader
                    .components
                    .get_mut(&id)
                    .and_then(|c| c.animation_mut())
                {
                    tracks.route_samples(actor.run, pose);
                }
            }
        }
    }
    if motion.detached_idle() {
        for id in std::iter::once(guid).chain(actor.animation.members.iter().map(|m| m.guid)) {
            if let Some(tracks) = reader
                .components
                .get_mut(&id)
                .and_then(|c| c.animation_mut())
            {
                tracks.release_route(actor.run);
            }
        }
    }
    actor.motion = motion;
    publish_distance(&mut reader.payloads, actor, p.distance)?;
    let notice = if p.stopped {
        Some(Notice::Stopped(2))
    } else if p.finished {
        Some(Notice::Stopped(if actor.motion.refused() {
            1
        } else if actor.body == Body::Animated && actor.index + 1 == actor.paths.len() {
            6
        } else {
            3
        }))
    } else if reader
        .routes
        .intervals
        .get_mut(&guid)
        .is_some_and(|c| c.due(seconds, actor.animation.speed))
    {
        let [x, y, z] = std::array::from_fn(|i| p.position[i] - old.position[i]);
        let ([dx, dy, dz, _], length) = segments::normalize([x, y, z, 0.]);
        let direction = if length > super::EPSILON {
            [dx, dy, dz]
        } else {
            rotate_vector(p.rotation, [0., 0., 1.])
        };
        Some(Notice::Travel(direction))
    } else {
        None
    };
    if reader.routes.trace.is_some() {
        let _ = writeln!(
            std::io::stderr(),
            "ROUTE_STEP slot={} follower={guid:016X} time={time} seconds={seconds} index={} distance={} position={:?} stopped={} finished={}",
            actor.slot, actor.index, p.distance, p.position, p.stopped, p.finished
        );
    }
    Ok(Advanced::Moved(p, notice, lost, events))
}

/// An event handler may destroy a follower or start a replacement even when
/// both the object id and the payload slot remain unchanged.
#[derive(Clone, Copy)]
struct Run {
    mount: u32,
    guid: u64,
    id: u64,
    handle: u32,
}

impl Run {
    fn with<T, E: From<Unsupported>>(
        &self,
        f: impl FnOnce(&mut Reader) -> Result<T, E>,
    ) -> Result<Option<T>, E> {
        let mut readers = READERS.lock().map_err(|_| Unsupported)?;
        let Some(reader) = readers.active.as_mut().filter(|r| r.handle == self.mount) else {
            return Ok(None);
        };
        if !reader
            .routes
            .followers
            .get(&self.guid)
            .is_some_and(|actor| actor.run == self.id)
        {
            return Ok(None);
        }
        f(reader).map(Some)
    }

    fn event(&self, reader: &mut Reader, notice: Notice) -> Result<Event, Unsupported> {
        let slot = reader.routes.followers[&self.guid].slot;
        let pos = reader
            .world
            .transform_pose(self.guid)
            .ok_or(Unsupported)?
            .position;
        let Some(SavedPayload::Route(route)) =
            reader.payloads.get_mut(slot).and_then(Option::as_mut)
        else {
            return Err(Unsupported);
        };
        let event = route.get_mut().notification(self.guid, notice, pos)?;
        if reader.routes.trace.is_some() {
            let _ = writeln!(
                std::io::stderr(),
                "ROUTE_EVENT slot={slot} follower={:016X} kind={} data={:?} travelled={} remaining={}",
                self.guid, event.kind, event.data, event.travelled, event.remaining
            );
        }
        Ok(event)
    }

    fn report(
        &self,
        notice: Notice,
        send: &mut impl FnMut(Event) -> Result<(), Unsupported>,
    ) -> Result<(), Failure> {
        if let Some(event) = self.with(|reader| at("event", self.event(reader, notice)))? {
            at(DELIVER, send(event))?;
        }
        Ok(())
    }

    /// Count a refusal once for each stage of a run, and name the stage. A
    /// stage that follows a sent event is counted every time.
    fn refuse(&self, reader: &mut Reader, stage: &'static str, agent: Option<u64>, time: u64) {
        let first = reader.routes.refused.insert((self.guid, self.id, stage));
        if !first && !AFTER_SEND.contains(&stage) {
            return;
        }
        if fail_traced(reader) {
            let agent = agent
                .map(|guid| format!(" agent={guid:016X}"))
                .unwrap_or_default();
            let _ = writeln!(
                std::io::stderr(),
                "ROUTE_FAIL follower={:016X} stage={stage} time={time}{agent}",
                self.guid
            );
        }
        record_unimplemented_in(reader, "Route_AdvanceFollowingRoute");
    }

    /// The effects of a step stay when a later stage of it fails.
    fn play(
        &self,
        time: u64,
        seconds: f32,
        send: &mut impl FnMut(Event) -> Result<(), Unsupported>,
    ) -> Result<(), Failure> {
        // Whoever stands at the destination is only news for the scripts, and
        // may be gone in the next frame. An answer that cannot be given is
        // counted and the walk goes on, as it does past a free destination.
        let obstructed = self.with(|r| {
            at("visibility", refresh_visibility(r, self.guid))?;
            let _ = crate::saved_native_reader::take_unsized_agent();
            Ok::<_, Failure>(blocked(r, self.guid).unwrap_or_else(|Unsupported| {
                let agent = crate::saved_native_reader::take_unsized_agent();
                self.refuse(r, "blocked", agent, time);
                false
            }))
        })?;
        if obstructed == Some(true) {
            self.report(Notice::Obstructed, send)?;
        }
        let Some(changes) = self.with(|r| at("changes", changes(r, self.guid, seconds)))? else {
            return Ok(());
        };
        for [from, to] in changes {
            self.report(Notice::Segment(from, to), send)?;
            let accepted = self
                .with(|reader| {
                    let actor = reader
                        .routes
                        .followers
                        .get_mut(&self.guid)
                        .ok_or(Unsupported)?;
                    let Some(SavedPayload::Route(route)) =
                        reader.payloads.get_mut(actor.slot).and_then(Option::as_mut)
                    else {
                        return Err(Unsupported);
                    };
                    actor.segments.accept(from);
                    route
                        .get_mut()
                        .publish_segment(&actor.paths, actor.index, from);
                    Ok::<_, Unsupported>(())
                })
                .map_err(|_| Failure::at("segment"))?;
            if accepted.is_none() {
                return Ok(());
            }
        }
        // Each question is kept with its reply, so a frame asks it only once.
        let (progress, notice, lost, events) = loop {
            match self.with(|r| advance(r, self.guid, seconds, time))? {
                None => return Ok(()),
                Some(Advanced::Moved(progress, notice, lost, events)) => {
                    break (progress, notice, lost, events)
                }
                Some(Advanced::Asked(ask, question)) => {
                    let before = self.with(|r| Ok::<_, Failure>(refused_calls(r)))?;
                    let allowed = question.ask();
                    self.with(|reader| {
                        let refused = before.as_ref().and_then(|b| refused_since(reader, b));
                        if let Some(entry) = refused.filter(|_| !allowed) {
                            if reader.routes.trace.is_some() {
                                let _ = writeln!(
                                    std::io::stderr(),
                                    "ROUTE_REFUSAL_IGNORED follower={:016X} ask={ask:?} entry={entry}",
                                    self.guid
                                );
                            }
                        }
                        let allowed = allowed || refused.is_some();
                        let actor = reader.routes.followers.get_mut(&self.guid);
                        actor.ok_or(Unsupported)?.motion.reply(ask, allowed);
                        Ok::<_, Failure>(())
                    })?;
                }
            }
        };
        location_events::flush();
        if lost {
            camera::disable_object_follow();
        }
        for event in events {
            match event.action {
                // The listener of the route hears the clips of its follower.
                ClipAction::Script { id, .. } if event.object == self.guid => {
                    self.report(Notice::Animation(id), send)?;
                }
                _ => deliver_clip_event(event),
            }
        }
        if let Some(notice) = notice {
            self.report(notice, send)?;
        }
        if progress.finished || progress.stopped {
            self.finish(progress.finished, send)?;
        }
        Ok(())
    }

    /// Take the follower off its route after the stop notice was sent.
    fn finish(
        &self,
        arrived: bool,
        send: &mut impl FnMut(Event) -> Result<(), Unsupported>,
    ) -> Result<(), Failure> {
        // The stop listener can still target the old body. The arrival
        // listener runs after detachment and may start a new route.
        let arrival = self.with(|r| {
            let event = arrived
                .then(|| self.event(r, Notice::Destination))
                .transpose();
            let event = at("arrival", event)?;
            route_animation::clear_body(r, self.guid);
            super::detach(r, self.guid);
            Ok::<_, Failure>(event)
        })?;
        if let Some(event) = arrival.flatten() {
            at(DELIVER, send(event))?;
        }
        Ok(())
    }

    /// End the route of a follower whose step cannot be made.
    ///
    /// The Sim stays where it stands and the script gets the failed route of
    /// the original, or the cancellation it has already asked for. Without
    /// this the script would wait for the end of the route for ever.
    fn give_up(
        &self,
        send: &mut impl FnMut(Event) -> Result<(), Unsupported>,
    ) -> Result<(), Failure> {
        let cancelled = self.with(|r| {
            let actor = r.routes.followers.get(&self.guid).ok_or(Unsupported)?;
            Ok::<_, Failure>(actor.stop.mode.is_some())
        })?;
        let Some(cancelled) = cancelled else {
            return Ok(());
        };
        self.report(Notice::Stopped(if cancelled { 2 } else { 1 }), send)?;
        self.finish(!cancelled, send)
    }
}

fn runs() -> Result<Vec<Run>, Unsupported> {
    let mut readers = READERS.lock().map_err(|_| Unsupported)?;
    let Some(reader) = readers.active.as_mut() else {
        return Ok(Vec::new());
    };
    if reader.routes.trace.is_some() {
        let _ = writeln!(
            std::io::stderr(),
            "ROUTE_DISPATCH followers={}",
            reader.routes.followers.len()
        );
    }
    // Destroying an object drops its follower; one left without an object
    // has nothing to move and is removed.
    let orphans: Vec<u64> = reader
        .routes
        .followers
        .keys()
        .copied()
        .filter(|&guid| reader.world.handle_for_guid(guid).is_none())
        .collect();
    for guid in orphans {
        if fail_traced(reader) {
            let _ = writeln!(
                std::io::stderr(),
                "ROUTE_FAIL follower={guid:016X} stage=orphan"
            );
        }
        reader.routes.followers.remove(&guid);
    }
    let mut runs = reader
        .routes
        .followers
        .iter()
        .filter_map(|(&guid, Follower { run, .. })| {
            Some(Run {
                mount: reader.handle,
                guid,
                id: *run,
                handle: reader.world.handle_for_guid(guid)?,
            })
        })
        .collect::<Vec<_>>();
    // Steering adds components at the head. The world allocates handles in
    // creation order, including dynamic objects added after mounting the save.
    runs.sort_unstable_by_key(|a| std::cmp::Reverse(a.handle));
    Ok(runs)
}

#[cfg(native_stubs)]
/// The effects of a gait go with it, however the route ended.
fn end_gait_effects(reader: &mut Reader) {
    let routes = &reader.routes;
    let walks = |id: &u64| {
        routes.followers.contains_key(id)
            || routes.stairs.contains_key(id)
            || routes
                .followers
                .values()
                .any(|f| f.animation.members.iter().any(|m| m.guid == *id))
    };
    let idle: Vec<u64> = routes
        .gait_effects
        .keys()
        .copied()
        .filter(|id| !walks(id))
        .collect();
    for id in idle {
        crate::saved_native_reader::sacs::retire_gait_effects(reader, id);
    }
}

pub(crate) fn advance_routes(time: u64, seconds: f32) -> bool {
    advance_with(time, seconds, &mut Event::deliver)
}

pub(super) fn advance_with(
    time: u64,
    seconds: f32,
    send: &mut impl FnMut(Event) -> Result<(), Unsupported>,
) -> bool {
    if !seconds.is_finite() || seconds <= 0. {
        return false;
    }
    if !super::stairs::advance(seconds) {
        return false;
    }
    location_events::flush();
    let Ok(runs) = runs() else {
        return false;
    };
    for run in runs {
        let mut sent = false;
        let played = run.play(time, seconds, &mut |event| {
            sent = true;
            send(event)
        });
        let Err(Failure { stage }) = played else {
            continue;
        };
        // A failed delivery loses the script's view, so it stops the pass. Any
        // other failure is refused once for each stage of a run and ends the
        // route; the others go on.
        let fatal = AFTER_SEND.contains(&stage);
        let Ok(mut readers) = READERS.lock() else {
            return false;
        };
        // A failing arrival callback can leave no follower or reader behind.
        let Some(reader) = readers.active.as_mut().filter(|r| r.handle == run.mount) else {
            if fatal {
                return false;
            }
            continue;
        };
        run.refuse(reader, stage, None, time);
        if fatal {
            return false;
        }
        drop(readers);
        let given_up = run.give_up(&mut |event| {
            sent = true;
            send(event)
        });
        // Without a route no event can be built: the follower stays queued,
        // unless a retry would repeat what was already sent.
        if let Err(Failure { stage }) = given_up {
            if sent || stage == DELIVER {
                return false;
            }
        }
    }
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            let routes = &mut reader.routes;
            let (followers, stairs) = (&routes.followers, &routes.stairs);
            routes.refused.retain(|(guid, run, _)| {
                followers.get(guid).is_some_and(|f| f.run == *run)
                    || stairs.get(guid).is_some_and(|s| s.run == *run)
            });
            #[cfg(native_stubs)]
            end_gait_effects(reader);
        }
    }
    true
}
