//! Clips attach the objects of a driver's roles to bones, release them,
//! destroy the driver's own props, let objects sound and show effects.

use super::super::swarm::{create_in, transition_in};
use super::super::{is_new_clip_failure, motion, slot_links, start_clip_sound, Reader};
use super::{listening_driver, props, query_trace, Origin};
use crate::saved_sacs::{BoneLink, ClipAction, EffectPlace, Listener, PreviousLink, RoleAction};
use anyhow::{Context, Result};
use oh_world::native_objects::{effect::EffectCommand, NativeTransform};
use std::sync::{Arc, Weak};

/// The only role a gait fills by itself: the one who walks.
const SELF_ROLE: u32 = 0x050c_5d67;

/// The object that holds a role for the clip that `object` plays.
fn role_object(reader: &mut Reader, object: u64, listener: Listener, role: u32) -> Option<u64> {
    let held = match listener {
        Listener::Gait if role == SELF_ROLE => object,
        Listener::Gait => *reader.routes.gait_effects.get(&object)?.get(&role)?,
        _ => return listening_driver(reader, listener)?.role_object(role),
    };
    reader.world.handle_for_guid(held).map(|_| held)
}

/// An effect that ends with the clip that started it.
pub(in crate::saved_native_reader) struct ClipEffect {
    clip: Weak<()>,
    name: u32,
    object: u64,
}

/// The effect a clip started before in the same place.
fn effect_in(
    reader: &mut Reader,
    object: u64,
    listener: Listener,
    place: &EffectPlace,
) -> Option<u64> {
    match place {
        EffectPlace::Role(role) => role_object(reader, object, listener, *role),
        EffectPlace::Clip { name, clip } => {
            let same = |effect: &&ClipEffect| {
                effect.name == *name && std::ptr::eq(effect.clip.as_ptr(), Arc::as_ptr(clip))
            };
            let effect = reader.clip_effects.iter().find(same)?.object;
            reader.world.handle_for_guid(effect).map(|_| effect)
        }
    }
}

/// Ends the effects of clips that are gone, whatever ended the clip.
pub(in crate::saved_native_reader) fn retire_clip_effects(reader: &mut Reader) {
    let lives = |effect: &ClipEffect| effect.clip.strong_count() != 0;
    if reader.clip_effects.iter().all(lives) {
        return;
    }
    let effects = std::mem::take(&mut reader.clip_effects);
    let (kept, ended) = effects.into_iter().partition::<Vec<_>, _>(lives);
    reader.clip_effects = kept;
    let mut ended: Vec<u64> = ended.into_iter().map(|effect| effect.object).collect();
    // Something else may have destroyed an effect before.
    ended.retain(|&effect| reader.world.effect(effect).is_some());
    let origin = Origin::detached("clip_end", 0, None);
    props::retire(reader, ended, &origin);
}

/// Ends the effects that the last clip of a gait has started.
pub(in crate::saved_native_reader) fn retire_gait_effects(reader: &mut Reader, object: u64) {
    if let Some(effects) = reader.routes.gait_effects.remove(&object) {
        let origin = Origin::detached("gait", 0, None);
        props::retire(reader, effects.into_values(), &origin);
    }
}

/// Replaces the roles of an event by the objects that hold them now.
pub(super) fn resolve(
    reader: &mut Reader,
    object: u64,
    listener: Listener,
    action: RoleAction,
) -> Option<ClipAction> {
    match action {
        RoleAction::Attach {
            child: role,
            parent,
            mut link,
        } => {
            let driver = listening_driver(reader, listener)?;
            let child = driver.role_object(role)?;
            let parent = driver.role_object(parent)?;
            // A prop of the driver never takes the slot for itself.
            link.occupy &= !driver.owns_role(role);
            reader.world.handle_for_guid(parent)?;
            if link.mirrored {
                let opposite = mirrored(reader, parent, link);
                let place = opposite.map_err(|error| report(reader, child, "attach", Err(error)));
                (link.bone, link.offset) = place.ok()?;
                link.mirrored = false;
            }
            if link.bone == 0 {
                report(reader, child, "attach", Ok(slot_links::NO_BONE));
                return None;
            }
            let current = current_link(reader, child)?;
            if link.keep {
                listening_driver(reader, listener)?.keep_link(role, current);
            }
            Some(ClipAction::Attach {
                child,
                parent,
                link,
            })
        }
        RoleAction::Detach { role, restore } => {
            let object = listening_driver(reader, listener)?.role_object(role)?;
            reader.world.handle_for_guid(object)?;
            let back = if restore {
                // Without an earlier attachment there is nothing to undo.
                Some(listening_driver(reader, listener)?.take_link(role)?)
            } else {
                None
            };
            Some(ClipAction::Detach { object, back })
        }
        RoleAction::Destroy { role } => {
            let driver = listening_driver(reader, listener)?;
            let object = driver.take_prop(role)?;
            Some(ClipAction::Destroy { object })
        }
        RoleAction::Sound {
            owner,
            surface,
            name,
            clip,
        } => {
            let mut held = |role| {
                let held = role_object(reader, object, listener, role)?;
                reader.world.handle_for_guid(held).map(|_| held)
            };
            Some(ClipAction::Sound {
                owner: held(owner),
                surface: held(surface),
                name,
                clip,
            })
        }
        // The driver is leaving, and its clip with it. So would the effect.
        RoleAction::Effect { .. } | RoleAction::StopEffect { .. } => None,
    }
}

/// `None` for an object that is gone or has no Transform.
fn current_link(reader: &Reader, object: u64) -> Option<PreviousLink> {
    let world = &reader.world;
    let state = world.get(world.handle_for_guid(object)?)?;
    let mut local = state.transform?;
    let Some(parent) = local.parent.as_mut() else {
        return state.world_transform().map(PreviousLink);
    };
    // Another object may have taken the slot since.
    let holder = world.slot_occupant(parent.guid, parent.slot_hash);
    parent.flags[0] = u8::from(parent.flags[1] == 0 && holder == Some(object));
    Some(PreviousLink(local))
}

/// Gives back a sound, which only [`play`] can start.
pub(super) fn carry_out(
    reader: &mut Reader,
    object: u64,
    action: ClipAction,
) -> Option<ClipAction> {
    match action {
        ClipAction::Role {
            listener,
            action:
                RoleAction::Effect {
                    start,
                    target,
                    link,
                    name,
                },
        } => start_effect(reader, object, listener, &start, target, link, &name)?,
        ClipAction::Role {
            listener,
            action: RoleAction::StopEffect { start },
        } => {
            let effect = effect_in(reader, object, listener, &start)?;
            reader.world.effect(effect)?;
            if query_trace() {
                eprintln!("CLIP_EVENT_EFFECT object={effect:016X} action=stop");
            }
            transition_in(reader, effect, EffectCommand::Stop { transition: 0 });
        }
        ClipAction::Role { listener, action } => {
            let action = resolve(reader, object, listener, action)?;
            return carry_out(reader, object, action);
        }
        ClipAction::Attach {
            child,
            parent,
            link,
        } => {
            let result = attach(reader, child, parent, link);
            report(reader, child, "attach", result);
        }
        ClipAction::Detach { object, back } => {
            let result = detach(reader, object, back);
            report(reader, object, "detach", result);
        }
        ClipAction::Destroy { object } => {
            reader.world.handle_for_guid(object)?;
            if query_trace() {
                eprintln!("CLIP_EVENT_DESTROY object={object:016X}");
            }
            let origin = Origin::detached("clip_event", 0, None);
            props::retire(reader, [object], &origin);
        }
        ClipAction::Sound { .. } => return Some(action),
        ClipAction::NextGait => retire_gait_effects(reader, object),
        ClipAction::Script { .. } | ClipAction::Show(_) => {}
    }
    None
}

/// An effect started before under the same name starts again, wherever this
/// event puts it. Without a carrier or its bone the effect stays where it is.
fn start_effect(
    reader: &mut Reader,
    object: u64,
    listener: Listener,
    start: &EffectPlace,
    target: Option<u32>,
    link: BoneLink,
    name: &str,
) -> Option<()> {
    if listener != Listener::Gait {
        listening_driver(reader, listener)?;
    }
    let held = effect_in(reader, object, listener, start);
    let target = match target {
        Some(role) => role_object(reader, object, listener, role),
        None => Some(object),
    };
    let effect = match held {
        Some(object) => {
            reader.world.effect(object)?;
            object
        }
        None => {
            let effect = create_in(reader, name.to_owned())?;
            match *start {
                EffectPlace::Clip { name, ref clip } => reader.clip_effects.push(ClipEffect {
                    clip: Arc::downgrade(clip),
                    name,
                    object: effect,
                }),
                EffectPlace::Role(role) if listener == Listener::Gait => {
                    let effects = reader.routes.gait_effects.entry(object).or_default();
                    effects.insert(role, effect);
                }
                EffectPlace::Role(role) => {
                    listening_driver(reader, listener)?.keep_effect(role, effect);
                }
            }
            effect
        }
    };
    if query_trace() {
        let target = target.unwrap_or_default();
        eprintln!(
            "CLIP_EVENT_EFFECT object={effect:016X} action=start name={name:?} target={target:016X} bone={:08X}",
            link.bone
        );
    }
    if let Some(target) = target {
        // No script knows of the effect, so a lost place stops nothing.
        if let Err(error) = attach(reader, effect, target, link) {
            if is_new_clip_failure(reader, &format!("{error:#}"), name) {
                eprintln!("Cannot attach effect {name:?} at a clip event: {error:#}");
            }
        }
    }
    transition_in(reader, effect, EffectCommand::Stop { transition: 0 });
    let command = EffectCommand::Start {
        transition: 0,
        notify: false,
    };
    transition_in(reader, effect, command);
    Some(())
}

/// Starts the sound of an event of the clip that `object` plays. Name
/// modifiers are managed code, so the reader must not be locked.
pub(super) fn play(object: u64, action: &ClipAction) {
    let ClipAction::Sound {
        owner,
        surface,
        name,
        clip,
    } = action
    else {
        return;
    };
    let owner = owner.unwrap_or(object);
    let handle = start_clip_sound(owner, *surface, name, *clip);
    if query_trace() {
        eprintln!("CLIP_EVENT_SOUND object={owner:016X} name={name:?} handle={handle}");
    }
}

/// The codes are those of `Slots_AttachToBoneWithOffsetImpl`. The original
/// ignores them. No script waits for the link, so an error is reported once
/// and is no refusal.
fn report(reader: &mut Reader, object: u64, action: &str, result: Result<i32>) {
    match result {
        Ok(code) if query_trace() => {
            eprintln!("CLIP_EVENT_LINK object={object:016X} action={action} code={code}");
        }
        Ok(_) => {}
        Err(error) => {
            let name = format!("{action} {object:016X}");
            if is_new_clip_failure(reader, &format!("{error:#}"), &name) {
                eprintln!("Cannot {name} at a clip event: {error:#}");
            }
        }
    }
}

fn attach(reader: &mut Reader, child: u64, parent: u64, link: BoneLink) -> Result<i32> {
    let (bone, offset) = if link.mirrored {
        mirrored(reader, parent, link)?
    } else {
        (link.bone, link.offset)
    };
    if bone == 0 {
        return Ok(slot_links::NO_BONE);
    }
    slot_links::attach_to_joint(reader, child, parent, bone, offset, link.occupy)
}

/// The opposite bone and the offset mirrored in X. A parent without this
/// bone keeps both as they are. Bone 0 stands for one without an opposite:
/// the original attaches nothing then.
fn mirrored(reader: &Reader, parent: u64, link: BoneLink) -> Result<(u32, NativeTransform)> {
    let Some(&(key, _)) = reader.animation_rigs.get(&parent) else {
        return Ok((link.bone, link.offset));
    };
    let data = crate::object_factory::saved_or_catalog(key)?.context("missing rig resource")?;
    let rig = oh_formats::rig::parse(&data)?;
    let Some(bone) = rig.bones.iter().find(|bone| bone.hash == link.bone) else {
        return Ok((link.bone, link.offset));
    };
    let opposite = bone.opposite.and_then(|index| rig.bones.get(index));
    let bone = opposite.map_or(0, |bone| bone.hash);
    let [px, py, pz] = link.offset.position;
    let [x, y, z, w] = link.offset.rotation;
    let offset = NativeTransform {
        position: [-px, py, pz],
        rotation: [x, -y, -z, w],
        parent: None,
    };
    Ok((bone, offset))
}

fn detach(reader: &mut Reader, object: u64, back: Option<PreviousLink>) -> Result<i32> {
    let Some(PreviousLink(place)) = back else {
        slot_links::trace_unplaced(reader, object, "clip");
        slot_links::detach(reader, object).context("unresolved pose")?;
        return Ok(0);
    };
    let parent = place
        .parent
        .filter(|parent| reader.world.handle_for_guid(parent.guid).is_some());
    let Some(parent) = parent else {
        // A holder that is gone leaves its place as if it were in the world.
        if slot_links::detach(reader, object).context("unresolved pose")? {
            let pose = NativeTransform {
                parent: None,
                ..place
            };
            motion::place_pose(reader, object, pose).context("unresolved place")?;
        }
        return Ok(0);
    };
    if parent.flags[1] != 0 {
        slot_links::attach_bone_in(reader, object, place, false)
    } else {
        slot_links::attach(reader, object, parent, false, Some((place, true)))
    }
}
