//! Finds the slots on other objects that the clips of a Sim hold on to.
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result};
use glam::{Mat4, Vec3};
use oh_anim::ik;
use oh_dbpf::Tgi;

use super::component_queries::playback::grips::{Grip, Grips, Holds};
use super::{clip_pose, Reader};
use crate::sim_frame::SimIkTargetV1;

/// The targets for the present place of `owner` and of what it holds. A Sim
/// whose clips reach for nothing but itself has none.
pub(super) fn of(reader: &Reader, owner: u64) -> Arc<[SimIkTargetV1]> {
    let tracks = reader.components.get(&owner).and_then(|c| c.tracks());
    let mut found = Vec::new();
    for (priority, grips) in tracks.into_iter().flat_map(|tracks| tracks.grips()) {
        clip_targets(reader, owner, priority, grips, &mut found);
    }
    // An empty list does not allocate.
    if found.is_empty() {
        Arc::default()
    } else {
        found.into()
    }
}

fn clip_targets(
    reader: &Reader,
    owner: u64,
    priority: u32,
    grips: &Grips,
    found: &mut Vec<SimIkTargetV1>,
) {
    let targets = match &grips.targets {
        Ok(targets) => targets,
        Err(reason) => return report(grips.clip, reason),
    };
    let first = found.len();
    let mut reaches_out = false;
    for chain in targets.chunk_by(|a, b| a.chain == b.chain) {
        let resolved: Result<Vec<_>> = chain
            .iter()
            .map(|grip| resolve(reader, owner, priority, grip))
            .collect();
        match resolved {
            Ok(targets) => {
                reaches_out |= targets.iter().any(|target| target.external != 0);
                found.extend(targets);
            }
            // The other targets of the chain would pull it elsewhere.
            Err(error) => report(
                grips.clip,
                &format!("chain {} is left out: {error:#}", chain[0].chain),
            ),
        }
    }
    if !reaches_out {
        found.truncate(first);
    }
}

fn resolve(reader: &Reader, owner: u64, priority: u32, grip: &Grip) -> Result<SimIkTargetV1> {
    let target = SimIkTargetV1 {
        priority,
        chain: grip.chain,
        index: grip.index,
        slot: grip.slot,
        ..Default::default()
    };
    let object = match grip.holds {
        Holds::Owner => return Ok(target),
        Holds::Object(object) if object == owner => return Ok(target),
        Holds::Object(object) => object,
        Holds::Nobody => anyhow::bail!("the role of its target has no object"),
    };
    anyhow::ensure!(
        reader.world.handle_for_guid(object).is_some(),
        "the object of its target is gone"
    );
    anyhow::ensure!(
        !reader.components.get(&object).is_some_and(|c| c.is_sim()),
        "its target is on another Sim"
    );
    let slot = clip_pose::joint(reader, object, grip.slot)?
        .with_context(|| format!("its target has no slot {:08X}", grip.slot))?;
    let place = |guid| {
        let pose = reader
            .world
            .world_pose(guid)
            .context("nothing to stand on")?;
        let axis = |v| Vec3::from_array(v).extend(0.);
        let position = Vec3::from_array(pose.position).extend(1.);
        anyhow::Ok(Mat4::from_cols(
            axis(pose.x_axis()),
            axis(pose.up),
            axis(pose.z_axis()),
            position,
        ))
    };
    let ik::Target::External(at) = ik::Target::relative(place(owner)?, place(object)?, slot)?
    else {
        anyhow::bail!("its target is not external");
    };
    Ok(SimIkTargetV1 {
        external: 1,
        translation: at.translation.to_array(),
        rotation: at.rotation.to_array(),
        ..target
    })
}

/// Every frame asks again, so a clip names each reason once.
fn report(clip: Tgi, reason: &str) {
    static NAMED: Mutex<BTreeSet<(Tgi, String)>> = Mutex::new(BTreeSet::new());
    let mut named = NAMED.lock().unwrap_or_else(PoisonError::into_inner);
    if named.insert((clip, reason.to_owned())) {
        eprintln!("IK of clip {clip} is not applied: {reason}");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use anyhow::Result;
    use oh_dbpf::{Package, PackageWriter, Tgi};
    use oh_formats::{audio_layers::name_hash, types};
    use oh_world::native_objects::NativeTransform;

    use super::super::component_queries::SavedComponents;
    use super::super::look_target::tests::{owner, rig};
    use super::super::{NativeObjects, SavedNativeReader, READERS, TEST_WORLD};
    use crate::saved_sacs::{ActiveClip, EventNames, Listener, TrackChange};
    use crate::sim_frame::pose::tests::linear_clip;

    const SIM: u64 = 11;
    const BICYCLE: u64 = 12;

    /// The clip of `rider`, whose first chain holds on to `actor`.
    fn riding(actor: &str) -> Result<Vec<u8>> {
        let mut bytes = linear_clip()?.1;
        bytes[..4].copy_from_slice(&types::CLIP.to_le_bytes());
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        let table = bytes.len() as u32 - 16;
        bytes[16..20].copy_from_slice(&table.to_le_bytes());
        // One chain with one target: each directory has a count and an offset.
        for word in [1u32, 4, 0, 1, 4, 2] {
            bytes.extend(word.to_le_bytes());
        }
        for name in [actor, "seat"] {
            let mut field = [0; 512];
            field[..name.len()].copy_from_slice(name.as_bytes());
            bytes.extend(field);
        }
        let own = bytes.len() as u32 - 20;
        bytes[20..24].copy_from_slice(&own.to_le_bytes());
        bytes.extend(b"rider\0");
        Ok(bytes)
    }

    #[test]
    fn a_clip_reaches_for_the_slot_of_the_object_in_its_role() -> Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        // The second bone of the bicycle is its seat, at (1, 1.5, 0).
        let mut bicycle = rig();
        let bone = bicycle.len() - 12;
        assert_eq!(bicycle[bone..bone + 4], 3u32.to_le_bytes());
        bicycle[bone..bone + 4].copy_from_slice(&name_hash("seat").to_le_bytes());
        let mut package = PackageWriter::new();
        package.add(key(types::RIG, 7), &bicycle, false)?;
        package.add(key(types::CLIP, 1), &riding("bicycle")?, false)?;
        package.add(key(types::CLIP, 2), &riding("rider")?, false)?;
        let package = Package::from_bytes(package.finish()?)?;
        let _resources = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;
        let object = |guid, position| {
            let mut object = owner();
            object.guid = guid;
            object.spatial.sim = guid == SIM;
            object.transform = Some(NativeTransform {
                position,
                // Half a turn about Y.
                rotation: [0., 1., 0., 0.],
                parent: None,
            });
            object
        };
        let world = NativeObjects::from_saved([
            object(SIM, [10., 0., 0.]),
            object(BICYCLE, [12., 1., 0.]),
        ])?;
        let mounted =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        let targets = |clip, ticket: ActiveClip| {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader
                .animation_rigs
                .insert(BICYCLE, (key(types::RIG, 7), false));
            let mut item = SavedComponents::created_object(true);
            let play = TrackChange::Play {
                object: SIM,
                priority: 5,
                clip: key(types::CLIP, clip),
                speed: 1.,
                flags: 0,
                ticket: Arc::new(ticket),
            };
            item.apply_sacs(play, Listener::Live(1)).unwrap();
            reader.components.insert(SIM, item);
            let playing = super::of(reader, SIM);
            // The clip lasts a second. Its last pose stays on the seat.
            let tracks = reader.components.get_mut(&SIM).unwrap();
            let tracks = tracks.animation_mut().unwrap();
            for _ in 0..3 {
                tracks.advance(0.75);
            }
            assert_eq!(super::of(reader, SIM), playing);
            playing
        };
        let role = name_hash("bicycle");
        let ticket = |object| ActiveClip {
            names: EventNames::restored(&[(role, role)], |_| object),
            holds_pose: true,
            ..ActiveClip::default()
        };
        let held = targets(1, ticket(BICYCLE));
        let [target] = held[..] else {
            panic!("{held:?}");
        };
        assert_eq!((target.priority, target.chain, target.index), (5, 0, 2));
        assert_eq!((target.external, target.slot), (1, name_hash("seat")));
        // The seat is at (11, 2.5, 0), and the Sim looks the other way.
        let gap = glam::Vec3::from(target.translation) - glam::Vec3::new(-1., 2.5, 0.);
        assert!(gap.length() < 1e-5, "{target:?}");
        // The state ends the name of a slot, or puts another target there.
        let ending = |end: &str| ActiveClip {
            ik_endings: vec![(role, end.into())],
            ..ticket(BICYCLE)
        };
        assert!(targets(1, ending("_01")).is_empty(), "there is no seat_01");
        let changed = |slot, end: &str| ActiveClip {
            ik_slots: vec![[0, 2, role, name_hash(slot)]],
            ..ending(end)
        };
        assert_eq!(targets(1, changed("se", "AT")), held);
        assert_eq!(targets(2, changed("seat", "")), held);
        // Nothing to hold on to, targets that are not known, and a clip that
        // holds on to the Sim itself.
        assert!(targets(1, ticket(0)).is_empty());
        for other in [
            ActiveClip {
                mirrored: true,
                ..ticket(BICYCLE)
            },
            ActiveClip {
                unknown_ik: Some("test"),
                ..ticket(BICYCLE)
            },
        ] {
            assert!(targets(1, other).is_empty());
        }
        assert!(targets(2, ticket(BICYCLE)).is_empty());
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }
}
