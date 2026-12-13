//! One opt-in census for the first non-empty Swarm frame of each world.
use std::{
    collections::BTreeMap,
    io::{self, Write},
    sync::Arc,
};

use super::{NativeObjects, Scene, SpritePackets};

pub(super) type Groups = BTreeMap<String, usize>;

pub(super) fn collect(scene: &Scene, world: &NativeObjects, packets: &SpritePackets) -> Groups {
    let mut groups = Groups::new();
    let names = scene
        .sources
        .iter()
        .filter_map(|(name, source)| Some((Arc::as_ptr(source.as_ref().ok()?.as_ref()?), name)))
        .collect::<BTreeMap<_, _>>();
    for (packet, source) in packets {
        let p = &packet.base;
        let name = world.effect(p.owner).map(|v| v.name.as_str());
        let visual = names.get(&Arc::as_ptr(source));
        let image = source
            .textures
            .get(&p.primary)
            .map(|texture| texture.key.to_string());
        let row = format!(
            "PARTICLE_SOURCE owner={:016X} lot={:016X} name={name:?} visual={visual:?} primary={:016X} image={image:?} secondary={:016X} format={} mode={:02X} flags={:04X} layer={} buffer={} word={:08X} byte={:02X} sort={} align={} stretch={}",
            p.owner,p.lot_id,p.primary,p.secondary,p.format,p.mode,p.flags,p.layer,p.buffer,p.mode_word,p.mode_byte,p.sort_offset,packet.align_mode,packet.velocity_stretch
        );
        *groups.entry(row).or_default() += 1;
    }
    for (&owner, error) in &scene.failed_starts {
        if let Some(effect) = world.effect(owner).filter(|effect| effect.started()) {
            *groups
                .entry(format!(
                    "PARTICLE_UNRESOLVED name={:?} reason=start error={error:?}",
                    effect.name
                ))
                .or_default() += 1;
        }
    }
    for (&owner, instance) in &scene.instances {
        let Some(effect) = world.effect(owner).filter(|effect| effect.started()) else {
            continue;
        };
        let pose = world.world_pose(owner).is_some();
        let view = scene.view.is_some();
        if !pose || !view || instance.frame_error.is_some() {
            let object = world.handle_for_guid(owner).and_then(|id| world.get(id));
            let parent = object.and_then(|obj| obj.transform?.parent);
            let attached = parent.map(|p| {
                format!(
                    "{:016X}/{:08X} pose={}",
                    p.guid,
                    p.slot_hash,
                    world.world_pose(p.guid).is_some()
                )
            });
            *groups
                .entry(format!(
                    "PARTICLE_UNRESOLVED name={:?} reason=frame pose={pose} view={view} error={:?} owner={owner:016X} parent={attached:?}",
                    effect.name, instance.frame_error
                ))
                .or_default() += 1;
        }
    }
    groups
}

pub(super) fn report(groups: Groups) {
    let mut out = io::stdout().lock();
    for (key, count) in groups {
        let _ = writeln!(out, "{key} count={count}");
    }
}
