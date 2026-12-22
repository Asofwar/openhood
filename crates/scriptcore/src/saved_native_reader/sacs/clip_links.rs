//! Clips attach the objects of a driver's roles to bones, release them and
//! destroy the driver's own props.

use super::super::{motion, record_unimplemented_in, slot_links, Reader};
use super::{listening_driver, props, query_trace, Origin};
use crate::saved_sacs::{BoneLink, ClipAction, Listener, PreviousLink, RoleAction};
use anyhow::{Context, Result};
use oh_world::native_objects::NativeTransform;

/// Replaces the roles of an event by the objects that hold them now.
pub(super) fn resolve(
    reader: &mut Reader,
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
            let current = current_link(reader, child)?;
            if link.keep && link.bone != 0 {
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

pub(super) fn carry_out(reader: &mut Reader, action: ClipAction) {
    match action {
        ClipAction::Role { listener, action } => {
            if let Some(action) = resolve(reader, listener, action) {
                carry_out(reader, action);
            }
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
            if reader.world.handle_for_guid(object).is_none() {
                return;
            }
            if query_trace() {
                eprintln!("CLIP_EVENT_DESTROY object={object:016X}");
            }
            let origin = Origin::detached("clip_event", 0, None);
            props::retire(reader, [object], &origin);
        }
        ClipAction::Script { .. } | ClipAction::Show(_) => {}
    }
}

/// The codes are those of `Slots_AttachToBoneWithOffsetImpl`. The original
/// ignores them, so only an error is a refusal.
fn report(reader: &mut Reader, object: u64, action: &str, result: Result<i32>) {
    match result {
        Ok(code) if query_trace() => {
            eprintln!("CLIP_EVENT_LINK object={object:016X} action={action} code={code}");
        }
        Ok(_) => {}
        Err(error) => {
            record_unimplemented_in(reader, "Slots_AttachToBoneWithOffsetImpl");
            eprintln!("Cannot {action} {object:016X} at a clip event: {error:#}");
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
/// bone keeps both as they are.
fn mirrored(reader: &Reader, parent: u64, link: BoneLink) -> Result<(u32, NativeTransform)> {
    let Some(&(key, _)) = reader.animation_rigs.get(&parent) else {
        return Ok((link.bone, link.offset));
    };
    let data = crate::object_factory::saved_or_catalog(key)?.context("missing rig resource")?;
    let rig = oh_formats::rig::parse(&data)?;
    if !rig.bones.iter().any(|bone| bone.hash == link.bone) {
        return Ok((link.bone, link.offset));
    }
    let bone = rig
        .bones
        .iter()
        .find(|bone| bone.hash == link.bone)
        .and_then(|bone| rig.bones.get(bone.opposite?))
        .map(|bone| bone.hash)
        .with_context(|| format!("rig {key} has no opposite of bone {:08X}", link.bone))?;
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
