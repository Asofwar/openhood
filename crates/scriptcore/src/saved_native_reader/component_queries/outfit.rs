//! In-game outfit requests. The two P/Invokes differ in whether the native
//! model-ready callback is supplied. The trailing delegate is not used here.
use std::ffi::c_void;

use anyhow::{Context, Result};

use super::{record_unimplemented, READERS};
use crate::{
    resources,
    sim_models::{
        swap::{self, callbacks::Callback},
        SavedSim,
    },
};

#[cfg(test)]
mod tests;

pub(crate) fn set(bytes: [u8; 16], guid: u64, ready: *mut c_void) {
    let entry = if ready.is_null() {
        "CASUtils_SetOutfitInGameObjectImpl"
    } else {
        "CASUtils_SetOutfitInGameObjectDelayedImpl"
    };
    if let Err(error) = request(bytes, guid, ready) {
        eprintln!("{entry}({guid:016X}): {error:#}");
        record_unimplemented(entry);
    }
}

fn request(bytes: [u8; 16], guid: u64, ready: *mut c_void) -> Result<()> {
    let Some(owner) = READERS
        .lock()
        .ok()
        .and_then(|state| state.active.as_ref().map(|r| r.handle))
    else {
        return Ok(());
    };
    let callback = Callback::retain(ready)?;
    let key = resources::managed_key(bytes);
    let outfit = resources::with_outfit(key, |source| {
        oh_formats::sim_presets::parse_simo(source)?;
        Ok(source.to_vec())
    });
    let Ok(outfit) = outfit else {
        // Failed resource loads signal readiness without changing the Sim.
        if let Some(callback) = callback {
            callback.ready(owner, guid);
        }
        return Ok(());
    };
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow::anyhow!("native reader lock poisoned"))?;
    let Some(reader) = readers.active.as_mut().filter(|r| r.handle == owner) else {
        return Ok(());
    };
    if reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
        .is_some_and(|object| object.spatial.model)
        && !reader.components.get(&guid).is_some_and(|c| c.is_sim())
    {
        // A non-Sim model (e.g. a mannequin) requires a separate scene receiver.
        anyhow::bail!("outfit assignment to a non-Sim model");
    }
    let deferred = callback.is_some();
    swap::request(
        owner,
        SavedSim {
            guid,
            outfit: Some(key),
            bytes: Some(outfit),
        },
        callback,
    )
    .context("queue the requested outfit")?;
    if let Some(sim) = reader
        .components
        .get_mut(&guid)
        .filter(|item| item.is_sim())
    {
        if deferred {
            sim.delayed_outfit = Some(key);
        } else {
            sim.sim_outfit = Some(Some(key));
        }
    }
    Ok(())
}

/// A body edit belongs to the current Sim, independent of delayed swaps.
pub(crate) fn shape(guid: u64, weights: [f32; 4]) {
    let Some(owner) = READERS.lock().ok().and_then(|readers| {
        let r = readers.active.as_ref()?;
        r.components.get(&guid)?.is_sim().then_some(r.handle)
    }) else {
        return;
    };
    let Some(model) = crate::sim_models::built_model(owner, guid) else {
        return;
    };
    if let Err(error) = resources::player_vfs()
        .and_then(|vfs| crate::sim_models::shape::apply(vfs, owner, guid, &model, weights))
    {
        eprintln!("Cannot update body shape for {guid:016X}: {error:#}");
        record_unimplemented("CASUtils_SetBodyShapeInGameObjectImpl");
    }
}

/// Direct model messages carry no outfit key. In particular they do not
/// replace the component's saved SIMO or its animation state.
pub(crate) fn set_model(handle: u32, guid: u64, ready: Option<*mut c_void>) {
    if handle == 0 {
        return;
    }
    let model = crate::sim_builder::model::lookup(handle);
    let callback = match Callback::retain(ready.unwrap_or(std::ptr::null_mut())) {
        Ok(callback) => callback,
        Err(error) => {
            eprintln!("Cannot retain ready callback for {guid:016X}: {error:#}");
            record_unimplemented("CASUtils_SetModelInGameObjectDelayedImpl");
            return;
        }
    };
    let Ok(readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_ref() else {
        return;
    };
    let receiver = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
        .is_some_and(|obj| {
            obj.spatial.model || reader.components.get(&guid).is_some_and(|c| c.is_sim())
        });
    if receiver {
        swap::install(reader.handle, guid, model, ready.is_some(), callback);
    } else if let Some(callback) = callback {
        callback.ready(reader.handle, guid);
    }
}

/// The Sim component copies the secondary key even when that key is null.
/// The scene promotes a replacement only when it actually owns one.
pub(crate) fn complete(guid: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if let Some(sim) = reader
        .components
        .get_mut(&guid)
        .filter(|item| item.is_sim())
    {
        sim.sim_outfit = Some(sim.delayed_outfit.take());
    }
    swap::complete(reader.handle, guid);
}
