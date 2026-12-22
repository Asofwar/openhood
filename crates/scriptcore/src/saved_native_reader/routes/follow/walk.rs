//! Offline walks of the saved routes, with the followers in or out of view.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use super::super::{ask_batch, run_plan, NativeRandom, PortalCalls, Request};
use super::*;
use crate::saved_native_reader::{
    camera, component_queries::playback, lot_queries, steering_flags,
};

/// The usual walk style of the save's Sims.
const STYLE: u32 = 0x7db1_6dbe;
/// `WalkStairs`, the style the stair script asks for.
const STAIR_STYLE: u32 = 0xb86d_a76c;

/// How one saved route was walked.
#[derive(Debug)]
pub(crate) struct Walk {
    pub(crate) follower: u64,
    pub(crate) started: bool,
    /// Frames spent in each body.
    pub(crate) bodies: BTreeMap<String, usize>,
    /// The route ended by itself, and how far from its goal.
    pub(crate) arrived: Option<f32>,
    pub(crate) walked: f32,
    pub(crate) longest_step: f32,
    pub(crate) route_time: Duration,
    pub(crate) length: f32,
    /// Frames in which the scripts would be told that the Sim is on a hill.
    pub(crate) on_hill: usize,
}

/// When the camera looks at the walker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum View {
    Never,
    Always,
    /// It turns to the walker and away from it after so many frames.
    Every(u64),
}

impl View {
    fn at(self, frame: u64) -> bool {
        match self {
            Self::Never => false,
            Self::Always => true,
            Self::Every(frames) => (frame / frames) % 2 == 0,
        }
    }
}

/// Plans and walks each saved route of a Sim in turn. The camera follows the
/// walker, or looks away from it.
pub(crate) fn walk_saved_routes(view: View, frame_time: f32, seconds: f32) -> Vec<Walk> {
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let slots: Vec<usize> = with(|reader| {
        *reader.routes.random.get_mut() = NativeRandom::new(1);
        (0..reader.payloads.len())
            .filter(|&slot| matches!(reader.payloads[slot], Some(SavedPayload::Route(_))))
            .collect()
    });
    let mut walks = Vec::new();
    for slot in slots {
        let handle = 0x7e00_0000 | slot as u32;
        let Some(follower) = with(|reader| {
            reader.object_handles.insert(handle, slot);
            let Some(SavedPayload::Route(route)) = &reader.payloads[slot] else {
                unreachable!("filtered to route payloads");
            };
            let guid = route.borrow().follower();
            let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
            (object.spatial.steering_kind == 1).then_some(guid)
        }) else {
            continue;
        };
        let mut calls = PortalCalls::new(7);
        for _ in 0..512 {
            let writes = {
                let readers = READERS.lock().expect("reader lock");
                let reader = readers.active.as_ref().expect("mounted reader");
                let _ = run_plan(reader, package.as_deref(), handle, Request::Plan, &calls);
                READERS.writes()
            };
            if calls.pending().is_none() {
                break;
            }
            ask_batch(&mut calls, writes, |_| Ok(0));
        }
        look(follower, view.at(0));
        let started = start_route(handle, animation(follower, STYLE), 3);
        let mut walk = Walk {
            follower,
            started,
            bodies: BTreeMap::new(),
            arrived: None,
            walked: 0.,
            longest_step: 0.,
            route_time: Duration::ZERO,
            length: 0.,
            on_hill: 0,
        };
        let mut goal = None;
        for frame in 0..(seconds / frame_time) as u64 {
            let Some((body, end, length)) = with(|reader| {
                let actor = reader.routes.followers.get(&follower)?;
                let end = actor.paths.last()?.end_point();
                let length = actor.paths.iter().map(|path| path.length).sum();
                Some((format!("{:?}", actor.body), end, length))
            }) else {
                break;
            };
            goal = end;
            walk.length = length;
            *walk.bodies.entry(body).or_default() += 1;
            look(follower, view.at(frame));
            let before = position(follower);
            let clock = Instant::now();
            // The listener of a route is a script, which does not run here.
            advance::advance_with(frame + 1, frame_time, &mut |_| Ok(()));
            walk.route_time += clock.elapsed();
            playback::advance(frame_time, frame_time);
            let step = distance(before, position(follower));
            walk.walked += step;
            walk.longest_step = walk.longest_step.max(step);
            walk.on_hill += usize::from(lot_queries::on_hill(follower));
        }
        if with(|reader| !reader.routes.followers.contains_key(&follower)) {
            walk.arrived = goal.map(|goal| distance(goal, position(follower)));
        }
        with(|reader| detach(reader, follower));
        walks.push(walk);
    }
    walks
}

/// How a Sim passed one flight of stairs.
#[derive(Debug)]
pub(crate) struct Climb {
    /// The script's `StairTraversalResult`: 0 is played, 2 is an instant move.
    pub(crate) result: u32,
    pub(crate) frames: usize,
    pub(crate) longest_step: f32,
    pub(crate) from_goal: f32,
}

/// Sends `sim` from one named end of a stair to the other. Direction 1 is up.
pub(crate) fn climb_saved_stair(
    stair: u64,
    sim: u64,
    direction: i32,
    ends: [(u32, [f32; 3]); 2],
    view: View,
) -> Climb {
    extern "system" fn passed(_: u64, _: u64, _: u8) -> i32 {
        1
    }
    let _ = stairs::oh_stair_callback_v1(Some(passed));
    let mut portal = [0; 80];
    portal[..4].copy_from_slice(&(stair as u32).to_le_bytes());
    portal[4..8].copy_from_slice(&((stair >> 32) as u32).to_le_bytes());
    portal[8..12].copy_from_slice(&direction.to_le_bytes());
    for (i, (name, position)) in ends.into_iter().enumerate() {
        portal[16 + i * 4..][..4].copy_from_slice(&name.to_le_bytes());
        portal[36 + i * 16..][..4].copy_from_slice(&1f32.to_le_bytes());
        for (j, value) in position.into_iter().enumerate() {
            portal[56 + i * 12 + j * 4..][..4].copy_from_slice(&value.to_le_bytes());
        }
    }
    with(|reader| placement::apply(reader, sim, ends[0].1, [0., 0., 0., 1.]))
        .expect("place the Sim at the stair");
    look(sim, view.at(0));
    let mut climb = Climb {
        result: stairs::begin(sim, portal, animation(sim, STAIR_STYLE)),
        frames: 0,
        longest_step: 0.,
        from_goal: 0.,
    };
    while climb.frames < 1800 && with(|reader| reader.routes.stairs.contains_key(&sim)) {
        look(sim, view.at(climb.frames as u64));
        let before = position(sim);
        advance::advance_with(climb.frames as u64 + 1, 1. / 30., &mut |_| Ok(()));
        climb.longest_step = climb.longest_step.max(distance(before, position(sim)));
        climb.frames += 1;
    }
    climb.from_goal = distance(ends[1].1, position(sim));
    climb
}

/// The script's animation argument for the Sim in one style.
fn animation(guid: u64, style: u32) -> [u8; 16] {
    let flags = steering_flags(guid).unwrap_or(0x108);
    let spec = [style, flags & 0x7f, 0x1000, flags & 0xff00];
    let mut bytes = [0; 16];
    for (chunk, word) in bytes.chunks_exact_mut(4).zip(spec) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    bytes
}

fn with<T>(run: impl FnOnce(&mut Reader) -> T) -> T {
    let mut readers = READERS.lock().expect("reader lock");
    run(readers.active.as_mut().expect("mounted reader"))
}

fn position(guid: u64) -> [f32; 3] {
    with(|reader| {
        reader
            .world
            .world_pose(guid)
            .map_or([0.; 3], |pose| pose.position)
    })
}

fn distance([a, b, c]: [f32; 3], [x, y, z]: [f32; 3]) -> f32 {
    (x - a).hypot(y - b).hypot(z - c)
}

fn look(guid: u64, at_it: bool) {
    let [x, y, z] = position(guid);
    let behind = if at_it { z - 12. } else { z + 12. };
    camera::set_position_and_target([x, y + 6., behind], [x, y, if at_it { z } else { z + 24. }]);
}
