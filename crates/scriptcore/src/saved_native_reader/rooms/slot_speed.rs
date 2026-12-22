//! Offline timing and exact record of slot positions in a mounted save.
//!
//! Every named slot of every placed object is asked for its entry and its
//! exit, for two path types and without one. The questions are repeated after
//! each kind of edit that can change the portals of a lot.

use std::{
    fmt::Write as _,
    time::{Duration, Instant},
};

use super::*;
use crate::saved_native_reader::{self as natives, tool_edit};

/// No path type, an adult human and the type of the unit tests.
const PATH_TYPES: [u32; 3] = [0, 0x120, 0x2108];

struct Owner {
    guid: u64,
    lot: u64,
    position: [f32; 3],
    names: Vec<u32>,
    portals: bool,
}

/// The placed objects with slots, those of the lots' portals first.
fn owners() -> Vec<Owner> {
    let mut found = Vec::new();
    {
        let readers = READERS.lock().expect("reader lock");
        let reader = readers.active.as_ref().expect("mounted reader");
        let routing = reader.routing.as_ref().expect("routing");
        for handle in 0..u32::try_from(reader.world.len() * 2).expect("object count") {
            let Some(object) = reader.world.get(handle) else {
                continue;
            };
            let Some(position) = object.world_position() else {
                continue;
            };
            let guid = object.guid;
            let lot = reader.locations.get(&guid).map_or(0, |l| l.lot);
            let portals = routing.portals_for_owner(lot, guid).next().is_some();
            found.push((guid, lot, position, portals, object.slot_resource));
        }
    }
    let mut owners: Vec<_> = found
        .into_iter()
        .filter_map(|(guid, lot, position, portals, key)| {
            let names = match key {
                Some(key) => crate::slots::find_slot_resource(key, |bytes| {
                    let table = lot::parse_slot_table(bytes)?;
                    let rows = table.routing.iter().chain(&table.containment);
                    Ok(rows.map(|slot| slot.name_hash).collect::<Vec<_>>())
                })
                .ok()??,
                None => built_slots(guid)
                    .ok()?
                    .iter()
                    .map(|slot| slot.name_hash)
                    .collect(),
            };
            (!names.is_empty()).then_some(Owner {
                guid,
                lot,
                position,
                names,
                portals,
            })
        })
        .collect();
    owners.sort_by_key(|owner| (!owner.portals, owner.guid));
    owners
}

/// The portal slot read from fully refreshed tables of all lots. An object
/// outside every lot keeps the point.
pub(crate) fn refreshed_portal_slot(
    object: u64,
    point: [f32; 4],
    path_type: u32,
    exit: bool,
) -> Result<[f32; 4]> {
    let package = crate::save_resource_scope::active_package()?.context("package")?;
    let readers = READERS.lock().expect("reader lock");
    let reader = readers.active.as_ref().context("reader")?;
    let Some(location) = reader.locations.get(&object) else {
        return Ok(point);
    };
    let snapped = portals(reader, &package, location.lot, |map| {
        map.world
            .portal_slot(point, object, path_type, exit)
            .map(Some)
            .map_err(|_| anyhow!("cannot resolve portal slot"))
    })?;
    Ok(snapped.unwrap_or(point))
}

/// Ask for every slot of the owners, append the exact answers and print the
/// time per call.
fn record<'a>(stage: &str, owners: impl Iterator<Item = &'a Owner>, text: &mut String) {
    let mut times: Vec<Duration> = Vec::new();
    for owner in owners {
        for &name in &owner.names {
            for path_type in PATH_TYPES {
                for exit in [0, 1] {
                    let started = Instant::now();
                    let at = crate::slots::slot_position(owner.guid, name, path_type, exit);
                    times.push(started.elapsed());
                    let [x, y, z] = at.map(f32::to_bits);
                    writeln!(
                        text,
                        "{stage} {:016X} {name:08X} {path_type:X} {exit} {x:08X} {y:08X} {z:08X}",
                        owner.guid
                    )
                    .expect("a string grows");
                }
            }
        }
    }
    times.sort_unstable();
    let total: Duration = times.iter().sum();
    let us = |time: Duration| time.as_secs_f64() * 1e6;
    let at = |part: usize| us(times[(times.len() - 1) * part / 100]);
    println!(
        "SLOT_SPEED {stage} calls={} mean_us={:.2} p50_us={:.2} p99_us={:.2} max_us={:.2}",
        times.len(),
        us(total) / times.len() as f64,
        at(50),
        at(99),
        at(100)
    );
}

/// Ask for all slots of the saved world, then for those of portal owners and
/// every `stride`th other object after each edit. Undo, attachment and
/// destruction come last.
pub(crate) fn record_slot_positions(stride: usize) -> String {
    let mut text = String::new();
    READERS
        .lock()
        .expect("reader lock")
        .active
        .as_mut()
        .expect("mounted reader")
        .pending_adds_started = true;
    let all = owners();
    let doors: Vec<_> = all.iter().filter(|owner| owner.portals).collect();
    println!(
        "SLOT_SPEED owners={} with_portals={}",
        all.len(),
        doors.len()
    );
    assert!(doors.len() > 60, "too few portal owners");
    let some = || {
        let others = all.iter().filter(|owner| !owner.portals);
        doors.iter().copied().chain(others.step_by(stride.max(1)))
    };
    record("saved", all.iter(), &mut text);
    for owner in doors.iter().step_by(7) {
        natives::set_portal_cost(owner.guid, 9.);
    }
    record("cost", some(), &mut text);
    for owner in doors.iter().skip(1).step_by(5) {
        natives::set_portal_permissions(owner.guid, 0);
    }
    record("permissions", some(), &mut text);
    for owner in all.iter().filter(|owner| !owner.portals).step_by(97) {
        let [x, y, z] = owner.position;
        natives::set_object_position(owner.guid, [x + 0.25, y, z]);
    }
    record("moved", some(), &mut text);
    natives::remove_portals(doors[3].guid);
    record("removed", some(), &mut text);
    let door = doors.iter().rev().find(|door| door.lot != doors[3].lot);
    let door = door.expect("portals on a second lot");
    let [x, y, z] = door.position;
    natives::add_portal(door.guid, [x, y, z], [x + 1., y, z], 2., 0xb0c2, 0, 0x80);
    record("added", some(), &mut text);
    natives::terrain::build();
    record("built", some(), &mut text);
    // A deletion with the building tools, and its undo.
    let suspended: Vec<_> = doors.iter().step_by(11).map(|o| o.guid).collect();
    let suspended: Vec<_> = suspended.into_iter().map(tool_edit::suspend).collect();
    record("suspended", some(), &mut text);
    suspended.into_iter().for_each(tool_edit::restore_suspended);
    record("restored", some(), &mut text);
    let loose = || all.iter().filter(|owner| !owner.portals);
    let mut attached = 0;
    for child in loose().step_by(101) {
        let mut slots = loose()
            .filter(|parent| parent.guid != child.guid && parent.lot != child.lot)
            .flat_map(|parent| parent.names.iter().map(|&name| (parent.guid, name)));
        let parent = slots.find(|&(parent, name)| {
            crate::slots::attach_to_slot(child.guid, parent, name, 1, 0) == 0
        });
        attached += usize::from(parent.is_some());
    }
    record("attached", some(), &mut text);
    let mut destroyed = 0;
    for owner in loose().skip(1).step_by(103) {
        let gone = natives::destroy_saved(owner.guid);
        destroyed += usize::from(matches!(gone, Ok(Some(_))));
    }
    record("destroyed", some(), &mut text);
    println!("SLOT_SPEED attached={attached} destroyed={destroyed}");
    assert!(attached > 5 && destroyed > 5, "too few edits took effect");
    text
}
