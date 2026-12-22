//! Reset the CAS graph that the managed editor already owns. Retaining the
//! same driver keeps its priority, other roles, filters and event queue.

use oh_dbpf::Tgi;
use oh_formats::{audio_layers::name_hash as name, save_native::sacs::GRAPH_TYPE};
use oh_world::native_objects::appearance::OpacityMessage;

use super::{advance_driver, commit, deliver, driver, first_driver, Frame, TrackChange, READERS};

fn graph_key() -> Tgi {
    Tgi {
        type_id: GRAPH_TYPE,
        group: 0,
        instance: crate::clip_ids::name_hash(b"cas"),
    }
}

fn parameters(flags: u32) -> [(u32, u32); 3] {
    let age = match flags & 0x7f {
        1 => name("baby"),
        // The graph's symbol is spelled with a single d.
        2 => name("todler"),
        4 => name("child"),
        8 => name("teen"),
        16 => name("young_adult"),
        32 => name("adult"),
        64 => name("elder"),
        _ => 0,
    };
    let sex = match flags & 0x3000 {
        0x1000 => name("male"),
        0x2000 => name("female"),
        _ => 0,
    };
    let species = match flags & 0xcf00 {
        0x100 => name("human"),
        0x200 => name("horse"),
        0x300 => name("cat"),
        0x400 => name("dog"),
        0x500 => name("littledog"),
        0x600 => name("deer"),
        0x700 => name("raccoon"),
        _ => 0,
    };
    [
        (name("x:Age"), age),
        (name("x:Sex"), sex),
        (name("x:Species"), species),
    ]
}

pub(crate) fn start(owner: u32, guid: u64, flags: u32) -> bool {
    let mut frame = Frame::default();
    let started = {
        let Ok(mut readers) = READERS.lock() else {
            return false;
        };
        let Some(reader) = readers.active.as_mut().filter(|r| r.handle == owner) else {
            return false;
        };
        if !reader
            .world
            .handle_for_guid(guid)
            .and_then(|id| reader.world.get(id))
            .is_some_and(|object| object.sacs)
            || !reader
                .components
                .get(&guid)
                .is_some_and(|c| c.has_animation_component())
        {
            return false;
        }
        let Some(handle) = first_driver(reader, guid, graph_key()) else {
            return false;
        };
        let Some(item) = driver(reader, handle) else {
            return false;
        };
        let actor = name("x");
        let enter = name("Enter");
        let loops = name("Loops");
        let (_, graph) = item.definition();
        if !item.has_actor(actor)
            || !graph.transitions.contains_key(&enter)
            || !graph.transitions.contains_key(&loops)
        {
            return false;
        }
        // A delayed pre-reset pose must not reclaim the same actor.
        item.replace_actor(actor, 0, &mut frame);
        for (key, value) in parameters(flags) {
            item.set_param(key, value);
        }
        frame.changes.push(TrackChange::StopAll { object: guid });
        item.replace_actor(actor, guid, &mut frame);
        let requested = item.enter(actor, enter, &mut frame).is_ok()
            && item.request(actor, loops, 0x40, &mut frame) == 0;
        reader
            .pending_sacs_entries
            .retain(|&queued| queued != handle);
        let origin = super::Origin::new(reader, "cas_reset", handle);
        let started = requested && advance_driver(reader, handle, &mut frame, &origin, true);
        commit(reader, &mut frame, &origin);
        started
    };
    deliver(frame);
    started
}

pub(crate) fn reveal(owner: u32, guid: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut().filter(|r| r.handle == owner) {
        reader.world.queue_model_opacity(
            guid,
            OpacityMessage {
                duration: 0.,
                force: false,
                start_argb: u32::MAX,
                target_argb: u32::MAX,
            },
        );
    }
}

#[cfg(test)]
mod tests;
