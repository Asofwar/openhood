use std::collections::BTreeMap;

use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{
        self,
        animation::{AnimationState, TrackMotion, Waiting},
    },
    save_native::{
        self,
        route::{self, ROUTE_GOAL_TYPE, ROUTE_TYPE},
        sacs::{self, DRIVER_TYPE},
        write,
    },
    types,
};

/// A body that cannot be read stops the whole load, so the test reads every
/// body of every save and names all that fail instead of the first. Animation
/// controllers and drivers must also write back to the same bytes.
#[test]
#[ignore = "requires the .nhd files of any saves in OPENHOOD_TEST_NHD, separated like PATH"]
fn reads_every_placement_and_native_body_of_a_save() -> Result<(), Box<dyn std::error::Error>> {
    let paths = std::env::var_os("OPENHOOD_TEST_NHD").ok_or("set OPENHOOD_TEST_NHD")?;
    let mut failures = Vec::new();
    for path in std::env::split_paths(&paths) {
        println!("{}", path.display());
        let found = failures.len();
        read_save(&Package::open(&path)?, &mut failures)?;
        for failure in &mut failures[found..] {
            failure.insert_str(0, &format!("{}: ", path.display()));
        }
    }
    assert!(failures.is_empty(), "{} {failures:#?}", failures.len());
    Ok(())
}

/// Whether every moving clip is found by its number, and setting its own time
/// again changes nothing.
fn plays_on(state: &AnimationState) -> bool {
    let tracks = state.tracks.iter().flatten();
    state.motions().iter().all(|saved| {
        let TrackMotion::Clips { current, queue, .. } = &saved.motion else {
            return true;
        };
        let track = tracks.clone().find(|t| t.priority == saved.priority);
        let root = track.and_then(|track| track.root.as_ref());
        current
            .iter()
            .chain(queue.iter().filter_map(Waiting::clip))
            .all(|clip| {
                let link = root.and_then(|root| root.link(clip.serial, clip.clip));
                link.is_some_and(|link| {
                    let mut same = link.clone();
                    if let Some(controller) = &mut same.controller {
                        controller.set_playback(clip.playback, false);
                    }
                    same == *link
                })
            })
    })
}

fn read_save(
    package: &Package,
    failures: &mut Vec<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut placements = 0;
    let mut components = 0;
    let mut controllers = BTreeMap::<u32, usize>::new();
    for entry in package
        .entries()
        .iter()
        .filter(|entry| (entry.tgi.type_id, entry.tgi.group) == (types::LOT_OBJECTS, 0))
    {
        let key = Tgi {
            type_id: types::LOT_KEYS,
            group: 0x00f0_b54d,
            instance: entry.tgi.instance,
        };
        let keys = package.entries().iter().find(|other| other.tgi == key);
        let keys = package.read(keys.ok_or("placement key table")?)?;
        let bytes = package.read(entry)?;
        let mut animations = Vec::new();
        let read = lot::parse_placements(&bytes).and_then(|group| {
            group.read_record_parts(&lot::parse_key_table(&keys)?, |placement, parts| {
                placements += 1;
                let tags = placement.prefix.components.iter();
                let animation = tags
                    .zip(parts)
                    .find(|(&tag, _)| tag == lot::ANIMATION_COMPONENT);
                animations.extend(animation.map(|(_, part)| (placement.prefix.id, *part)));
            })
        });
        if let Err(error) = read {
            failures.push(format!("group {:016X}: {error}", entry.tgi.instance));
        }
        for (object, part) in animations {
            components += 1;
            match AnimationState::parse(part) {
                Ok(state) => {
                    state.visit(&mut |controller| {
                        *controllers.entry(controller.type_id()).or_default() += 1;
                    });
                    if state.to_bytes() != part || !plays_on(&state) {
                        failures.push(format!("animation of {object:016X} differs"));
                    }
                }
                Err(error) => failures.push(format!("animation of {object:016X}: {error}")),
            }
        }
    }

    let table = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == save_native::NATIVE_PAYLOAD_KEY);
    let mut kinds = BTreeMap::<u32, usize>::new();
    // Travel data has no native bodies.
    let bytes = table.map(|entry| package.read(entry)).transpose()?;
    let payloads = bytes.as_deref().map(save_native::parse).transpose()?;
    for (ordinal, payload) in payloads.iter().flat_map(|payloads| payloads.iter()) {
        *kinds.entry(payload.type_id).or_default() += 1;
        let error = match payload.type_id {
            ROUTE_TYPE => route::parse_route(payload.bytes)
                .err()
                .map(|e| e.to_string()),
            ROUTE_GOAL_TYPE => route::parse_goal(payload.bytes)
                .err()
                .map(|e| e.to_string()),
            DRIVER_TYPE => match sacs::parse_driver(payload) {
                Ok(driver) => {
                    (write::driver(&driver)? != payload.bytes).then(|| "differs".to_owned())
                }
                Err(error) => Some(error.to_string()),
            },
            _ => Some("unknown type".to_owned()),
        };
        if let Some(error) = error {
            failures.push(format!("body {ordinal} {:08X}: {error}", payload.type_id));
        }
    }
    println!(
        "  {placements} placements, {components} animations, controllers {controllers:08X?}, \
         native bodies {kinds:08X?}"
    );
    Ok(())
}
