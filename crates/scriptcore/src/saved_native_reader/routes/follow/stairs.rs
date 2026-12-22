//! A portal traverse owns Steering independently of an ordinary route.
//! Both completion and camera callbacks may re-enter the reader.
use super::{
    motion, placement,
    route_animation::{self, StairMotion},
    Reader, READERS,
};
use crate::{
    route_plan::Unsupported,
    route_search::world::RouteFilter,
    saved_native_reader::{
        camera, manager_for_position, routes::obstruction::query_world, sacs::deliver_clip_event,
    },
    saved_sacs::ClipEvent,
};
use oh_world::native_objects::NativeTransform;
use std::{cell::Cell, io::Write, sync::OnceLock};

type Completed = extern "system" fn(u64, u64, u8) -> i32;
static COMPLETED: OnceLock<Completed> = OnceLock::new();

// The managed bridge registers this symbol by name once per runtime.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_stair_callback_v1(callback: Option<Completed>) -> i32 {
    i32::from(callback.is_some_and(|f| COMPLETED.set(f).is_ok()))
}

#[derive(Clone)]
struct Portal {
    owner: u64,
    direction: i32,
    slots: [u32; 2],
    poses: [NativeTransform; 2],
}

impl Portal {
    fn decode(data: [u8; 80]) -> Option<Self> {
        let word = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
        let v = |i| f32::from_bits(word(i));
        let poses = std::array::from_fn(|i| NativeTransform {
            rotation: std::array::from_fn(|j| v(24 + i * 16 + j * 4)),
            position: std::array::from_fn(|j| v(56 + i * 12 + j * 4)),
            parent: None,
        });
        if !poses
            .iter()
            .flat_map(|p| p.position.into_iter().chain(p.rotation))
            .all(f32::is_finite)
        {
            return None;
        }
        Some(Self {
            owner: u64::from(word(0)) | (u64::from(word(4)) << 32),
            direction: word(8) as i32,
            slots: [word(16), word(20)],
            poses,
        })
    }

    fn count(&self, reader: &Reader) -> i32 {
        let Some(lot) = manager_for_position(
            reader.global_object_group,
            &reader.lot_ids,
            reader.routing.as_ref(),
            0,
            self.poses[1].position,
        ) else {
            return 0;
        };
        let Some(stair) = reader
            .routing
            .as_ref()
            .and_then(|w| w.modular_stair(lot, self.owner))
        else {
            return 0;
        };
        let span = match stair.orientation {
            0 => stair.to.x - stair.from.x,
            2 => stair.from.z - stair.to.z,
            4 => stair.from.x - stair.to.x,
            6 => stair.to.z - stair.from.z,
            _ => 0.,
        };
        (span * 4. + 0.5) as i32
    }

    /// Whether someone or something stands at the end the Sim walks to.
    fn obstructed(&self, reader: &Reader, id: u64, returning: bool) -> Result<bool, Unsupported> {
        let slot = self.slots[usize::from(!returning)];
        let filter = RouteFilter {
            options: [4 << 32, 0],
            ..Default::default()
        };
        query_world(reader, filter, |w| {
            w.direct_slot(self.owner, slot, true, id, 0, true)
        })
        .map(|code| code == 3)
    }
}

#[derive(Clone)]
pub(in crate::saved_native_reader) struct Traverse {
    pub(super) run: u64,
    portal: Portal,
    motion: StairMotion,
    /// Where the pass began, facing the flight.
    start: NativeTransform,
    from: NativeTransform,
    goal: Option<NativeTransform>,
}

/// Name a visible Sim that has no stair profile or no first clip and is moved
/// to the far end instead: once for each kind of Sim and direction.
fn unanimated(reader: &mut Reader, id: u64, spec: [u32; 4], direction: i32) {
    if !reader.routes.unanimated_stairs.insert((spec, direction)) {
        return;
    }
    let [style, age, gender, species] = spec;
    let stage = format!(
        "stairs-clip style={style:08X} age={age} gender={gender} species={species:X} direction={direction}"
    );
    refuse(reader, id, &stage);
}

/// `OPENHOOD_ROUTE_TRACE` shows how a pass began and ended. An ordinary route
/// has no step while a Sim is on the stairs.
fn trace(reader: &Reader, id: u64, state: std::fmt::Arguments<'_>, at: &NativeTransform) {
    if reader.routes.trace.is_some() {
        let _ = writeln!(
            std::io::stderr(),
            "ROUTE_STAIRS follower={id:016X} {state} position={:?} rotation={:?}",
            at.position,
            at.rotation
        );
    }
}

/// Start the pass, or put the Sim at the far end when nobody can see it.
/// The code is the script's `StairTraversalResult`.
fn start(
    reader: &mut Reader,
    id: u64,
    portal: Portal,
    anim: [u8; 16],
) -> Result<(u32, bool), Unsupported> {
    let object = reader
        .world
        .handle_for_guid(id)
        .and_then(|h| reader.world.get(h))
        .filter(|o| o.spatial.steering)
        .ok_or(Unsupported)?;
    let [mut from, to] = portal.poses;
    let can_play = object.spatial.steering_kind == 1
        && COMPLETED.get().is_some()
        && reader
            .components
            .get(&id)
            .is_some_and(|c| c.samples().is_some())
        && (camera::steering_visible(reader, id).unwrap_or(false)
            || camera::steering_at(reader, id, from.position).unwrap_or(false)
            || camera::steering_at(reader, id, to.position).unwrap_or(false));
    super::detach(reader, id);
    let delta = [
        to.position[0] - from.position[0],
        0.,
        to.position[2] - from.position[2],
    ];
    if delta[0] != 0. || delta[2] != 0. {
        from.rotation = motion::orientation(delta);
    }
    let spec = route_animation::decode_spec(anim);
    let motion =
        can_play.then(|| StairMotion::new(spec, portal.direction, portal.count(reader), from, to));
    if matches!(motion, Some(None)) {
        unanimated(reader, id, spec, portal.direction);
    }
    let Some(motion) = motion.flatten() else {
        // The original also takes the script's rotation as it is here.
        let lost = placement::apply(reader, id, to.position, to.rotation)?;
        trace(reader, id, format_args!("state=skipped"), &to);
        return Ok((2, lost));
    };
    let lost = placement::apply(reader, id, from.position, from.rotation)?;
    let direction = portal.direction;
    trace(
        reader,
        id,
        format_args!("state=started direction={direction}"),
        &from,
    );
    reader.routes.run_id = reader.routes.run_id.wrapping_add(1);
    let run = reader.routes.run_id;
    route_animation::set_body(reader, id, false);
    reader.routes.stairs.insert(
        id,
        Traverse {
            run,
            portal,
            motion,
            start: from,
            from,
            goal: None,
        },
    );
    Ok((0, lost))
}

/// Put `id` on a one-step stair under the synthetic locomotion table.
#[cfg(test)]
pub(in crate::saved_native_reader) fn test_traverse(reader: &mut Reader, id: u64) {
    let from = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: None,
    };
    let to = NativeTransform {
        position: [0., 1., 1.],
        ..from
    };
    let motion = StairMotion::new([0, 32, 4096, 0x100], 1, 1, from, to).unwrap();
    let portal = Portal {
        owner: 0,
        direction: 1,
        slots: [0; 2],
        poses: [from, to],
    };
    reader.routes.stairs.insert(
        id,
        Traverse {
            run: 1,
            portal,
            motion,
            start: from,
            from,
            goal: None,
        },
    );
}

/// `StairTraversalResult` of a pass that did not start. The script takes code
/// 0 for a running pass and would wait for its end for ever.
const FAILED: u32 = 1;

pub(crate) fn begin(id: u64, data: [u8; 80], anim: [u8; 16]) -> u32 {
    let (status, lost) = {
        let Ok(mut readers) = READERS.lock() else {
            return FAILED;
        };
        let Some(reader) = readers.active.as_mut() else {
            return FAILED;
        };
        Portal::decode(data)
            .ok_or(Unsupported)
            .and_then(|portal| start(reader, id, portal, anim))
            .unwrap_or_else(|Unsupported| {
                refuse(reader, id, "stairs-start");
                (FAILED, false)
            })
    };
    if lost {
        camera::disable_object_follow();
    }
    status
}

fn release(reader: &mut Reader, id: u64, run: u64) {
    if let Some(tracks) = reader
        .components
        .get_mut(&id)
        .and_then(|c| c.animation_mut())
    {
        tracks.release_route(run);
    }
    route_animation::clear_body(reader, id);
}

pub(super) fn detach(reader: &mut Reader, id: u64) {
    if let Some(actor) = reader.routes.stairs.remove(&id) {
        release(reader, id, actor.run);
    }
}

/// A step that cannot be evaluated is counted as a refusal and ends its pass
/// the way an abandoned climb ends: the Sim is back at the start and the
/// script gets an unsuccessful completion.
///
/// A failed completion callback is a transport failure and stops the
/// dispatch pass.
pub(super) fn advance(seconds: f32) -> bool {
    let mut finished = Vec::new();
    let mut events = Vec::new();
    let mut lost = false;
    let mut valid = true;
    {
        let Ok(mut readers) = READERS.lock() else {
            return false;
        };
        let Some(reader) = readers.active.as_mut() else {
            return true;
        };
        for (id, mut actor) in std::mem::take(&mut reader.routes.stairs).into_iter().rev() {
            let before = actor.clone();
            let mut samples = Vec::new();
            let unknown_exit = Cell::new(false);
            let step = actor.motion.tick(
                seconds,
                &mut actor.from,
                &mut actor.goal,
                |back| {
                    // An exit that cannot be tested counts as free.
                    let blocked = actor.portal.obstructed(reader, id, back);
                    blocked.unwrap_or_else(|Unsupported| {
                        unknown_exit.set(true);
                        false
                    })
                },
                &mut samples,
            );
            if unknown_exit.get() {
                refuse(reader, id, "stairs-exit");
            }
            let update = step.and_then(|(pose, done)| {
                // Look up the tracks before moving, so a refused step changes nothing.
                let animated = reader
                    .components
                    .get(&id)
                    .is_some_and(|c| c.has_animation_component());
                if !done && !animated {
                    return Err(Unsupported);
                }
                lost |= placement::apply(reader, id, pose.position, pose.rotation)?;
                if !done {
                    reader
                        .components
                        .get_mut(&id)
                        .and_then(|c| c.animation_mut())
                        .ok_or(Unsupported)?
                        .route_samples(actor.run, &samples);
                }
                Ok(done)
            });
            if update.is_ok() {
                let heard = actor.motion.take_events().into_iter();
                events.extend(heard.map(|action| ClipEvent { object: id, action }));
            }
            match update {
                Ok(false) => {
                    reader.routes.stairs.insert(id, actor);
                    continue;
                }
                Err(Unsupported) => {
                    refuse(reader, id, "stairs-step");
                    let start = before.start;
                    lost |= placement::apply(reader, id, start.position, start.rotation)
                        .unwrap_or(false);
                    trace(reader, id, format_args!("state=failed"), &start);
                    release(reader, id, before.run);
                    finished.push((before.portal.owner, id, false));
                    continue;
                }
                Ok(true) => {}
            }
            release(reader, id, actor.run);
            let success =
                !actor.motion.returning() || actor.portal.slots[0] == actor.portal.slots[1];
            let state = format_args!("state=ended success={success}");
            trace(reader, id, state, &actor.from);
            finished.push((actor.portal.owner, id, success));
        }
    }
    if lost {
        camera::disable_object_follow();
    }
    events.into_iter().for_each(deliver_clip_event);
    for (stairs, actor, success) in finished {
        if !COMPLETED
            .get()
            .is_some_and(|notify| crate::callback::ran(notify(stairs, actor, u8::from(success))))
        {
            valid = false;
            if let Ok(mut readers) = READERS.lock() {
                if let Some(reader) = readers.active.as_mut() {
                    refuse(reader, actor, "stairs-completed");
                }
            }
        }
    }
    valid
}

/// Count a refusal of the pass and name its stage.
fn refuse(reader: &mut Reader, id: u64, stage: &str) {
    if super::advance::fail_traced(reader) {
        let _ = writeln!(
            std::io::stderr(),
            "ROUTE_FAIL follower={id:016X} stage={stage}"
        );
    }
    crate::saved_native_reader::record_unimplemented_in(reader, "RouteManager_BeginPortalRouting");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portal_has_two_rotations_before_the_positions() {
        let mut data = [0; 80];
        data[0..8].copy_from_slice(&u64::MAX.to_le_bytes());
        data[24..28].copy_from_slice(&0.25f32.to_le_bytes());
        data[52..56].copy_from_slice(&1f32.to_le_bytes());
        data[76..80].copy_from_slice(&9f32.to_le_bytes());
        let p = Portal::decode(data).unwrap();
        assert_eq!(p.owner, u64::MAX);
        assert_eq!(p.poses[0].rotation[0], 0.25);
        assert_eq!(p.poses[1].rotation[3], 1.);
        assert_eq!(p.poses[1].position[2], 9.);
        data[76..80].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Portal::decode(data).is_none());
    }
}
