//! Repeat the goals of a live session on the mounted save.

use super::*;

/// The options of a scripted walk and the path type of an adult Sim.
const OPTIONS: [u64; 2] = [0x1000_0008_20A1_4510, 2];
const PATH: u32 = 0x2110;

/// One radial goal of a Sim.
pub(crate) struct Ask {
    pub(crate) follower: u64,
    pub(crate) target: u64,
    pub(crate) center: [f32; 3],
    pub(crate) radii: [f32; 2],
    pub(crate) lot: u64,
    pub(crate) rooms: Vec<i32>,
}

/// Position of an object and its lot, level and room.
pub(crate) fn placed(guid: u64) -> Option<([f32; 3], (u64, i32, i32))> {
    let position = {
        let readers = super::super::READERS.lock().ok()?;
        let world = &readers.active.as_ref()?.world;
        world.transform_pose(guid)?.position
    };
    Some((position, super::super::object_location(guid)?))
}

/// A new route with the options of a scripted walk.
fn walk(follower: u64, path_type: u32) -> u32 {
    let handle = create::create(follower, path_type);
    {
        let mut readers = super::super::READERS.lock().expect("reader lock");
        let reader = readers.active.as_mut().expect("mounted reader");
        let slot = reader.object_handles[&handle];
        let Some(SavedPayload::Route(route)) = &mut reader.payloads[slot] else {
            panic!("a new route");
        };
        for (bits, secondary) in OPTIONS.into_iter().zip([false, true]) {
            route.get_mut().set_option(bits as i64, true, secondary);
        }
    }
    handle
}

/// Plans to the goal as a script does and returns the status. The search
/// writes its trace to stderr.
pub(crate) fn plan(ask: &Ask) -> u32 {
    let handle = walk(ask.follower, PATH);
    {
        let mut readers = super::super::READERS.lock().expect("reader lock");
        let reader = readers.active.as_mut().expect("mounted reader");
        reader.routes.trace = Trace::new(Some("1"));
    }
    create::set_rooms(handle, ask.lot, Some(Some(ask.rooms.clone())), 2);
    assert!(create::add(
        handle,
        0,
        1.0,
        Some(None),
        around(ask.target, ask.center, ask.radii)
    ));
    status(handle)
}

fn around(
    target: u64,
    center: [f32; 3],
    [min_radius, max_radius]: [f32; 2],
) -> oh_formats::save_native::route::DestinationShape {
    oh_formats::save_native::route::DestinationShape::Radial {
        cone_vector: [0.0, 0.0, 1.0],
        center_point: center,
        target_id: target,
        facing_preference: 0,
        cone_angle_radians: std::f32::consts::TAU,
        min_radius,
        max_radius,
        preferred_radius: -1.0,
        preferred_spacing: std::f32::consts::PI / 8.5,
        vertical_raycast_offset: 0.0,
    }
}

fn status(handle: u32) -> u32 {
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let result = dispatch(
        "Route_Plan",
        |reader, calls| run_plan(reader, package.as_deref(), handle, Request::Plan, calls),
        |_| Ok(0),
    );
    u32::from_le_bytes(result[..4].try_into().expect("a status word"))
}

/// Sends the Sims that had a route when the save was written, in turn, to
/// every named slot of every placed object and to a ring around it. Returns
/// how many plans ended with each status, and how many were refused.
pub(crate) fn sweep() -> (BTreeMap<u32, usize>, usize) {
    let mut sims = BTreeMap::new();
    let mut targets = Vec::new();
    {
        let readers = super::super::READERS.lock().expect("reader lock");
        let reader = readers.active.as_ref().expect("mounted reader");
        for payload in reader.payloads.iter().flatten() {
            if let SavedPayload::Route(route) = payload {
                let route = route.borrow();
                sims.insert(route.follower(), route.plan_state().path_type);
            }
        }
        sims.retain(|&sim, _| {
            matches!(
                follower_pose(&reader.world, &reader.dynamic, sim),
                Ok(Some(_))
            )
        });
        for handle in 0..u32::try_from(reader.world.len() * 2).expect("object count") {
            let Some(object) = reader.world.get(handle) else {
                continue;
            };
            if let Some(position) = object.world_position() {
                targets.push((object.guid, position, object.slot_resource));
            }
        }
    }
    let sims: Vec<_> = sims.into_iter().collect();
    println!("SWEEP sims={} targets={}", sims.len(), targets.len());
    let mut statuses = BTreeMap::new();
    let mut next = sims.iter().cycle();
    for (index, (target, position, slots)) in targets.into_iter().enumerate() {
        if index % 500 == 0 {
            println!("SWEEP target={index} statuses={statuses:?}");
        }
        let names = slots.and_then(|key| {
            crate::slots::find_slot_resource(key, |bytes| {
                let table = oh_formats::lot::parse_slot_table(bytes)?;
                let names = table.routing.iter().map(|slot| slot.name_hash);
                Ok(names.collect::<Vec<_>>())
            })
            .ok()?
        });
        let &(sim, path_type) = next.next().expect("a Sim with a route");
        let slots = names.unwrap_or_default().into_iter().map(Some);
        for name in slots.chain([None]) {
            let handle = walk(sim, path_type);
            assert!(match name {
                None => create::add(
                    handle,
                    0,
                    1.,
                    Some(None),
                    around(target, position, [1., 3.])
                ),
                Some(name) => create::add_slots(
                    handle,
                    0,
                    1.,
                    Some(None),
                    create::SlotArray {
                        slot_type: path_type,
                        snap: false,
                        target,
                        hashes: Some(vec![name]),
                        weights: Some(None),
                    },
                ),
            });
            *statuses.entry(status(handle)).or_default() += 1;
            super::super::release_object(handle, 0x25);
        }
    }
    let readers = super::super::READERS.lock().expect("reader lock");
    let reader = readers.active.as_ref().expect("mounted reader");
    let refused = reader.routes.refusals.borrow().total();
    (statuses, refused)
}
