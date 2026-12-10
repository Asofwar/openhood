//! World footprint imports over the saved Footprint components.

use std::collections::HashMap;

use anyhow::{anyhow, Context, Result};

use super::{SavedNativeReader, READERS};
use crate::{
    footprints::{self, FootprintState, SavedFootprint},
    record_native_call,
};

const ENABLE: &str = "World_ObjectEnableFootprint";
const IS_ENABLED: &str = "World_ObjectIsFootprintEnabled";
const RESET: &str = "World_ObjectResetFootprintState";
/// Name recorded when a changed footprint cannot reach the managed event.
const CHANGED_EVENT: &str = "World.OnFootprintChanged";

/// Status of an enable request: no Footprint component.
pub(crate) const ENABLE_ABSENT: i32 = 0;
/// Status of an enable request: the component exists and no flag changed.
pub(crate) const ENABLE_UNCHANGED: i32 = 1;
/// Status of an enable request: a flag changed and the managed event is due.
pub(crate) const ENABLE_CHANGED: i32 = 2;

/// Lazily resolved footprint state of one saved object.
pub(crate) enum ObjectFootprint {
    Saved(SavedFootprint),
    Loaded(FootprintState),
    Unavailable,
}

enum Lookup<R> {
    /// The object is unknown or has no Footprint component.
    Absent,
    /// The component exists, but its state could not be modelled.
    Unknown,
    Known(R),
}

impl SavedNativeReader {
    /// Installs the saved Footprint components of the mounted world.
    pub(crate) fn set_footprints(&self, saved: HashMap<u64, SavedFootprint>) -> Result<()> {
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        let reader = readers
            .active
            .as_mut()
            .filter(|reader| reader.handle == self.handle)
            .context("saved native reader was unmounted")?;
        reader.footprints = saved
            .into_iter()
            .map(|(guid, footprint)| (guid, ObjectFootprint::Saved(footprint)))
            .collect();
        Ok(())
    }
}

/// Runs `apply` on the object's footprint state, reading its resources on first use.
///
/// The resources are read without the reader lock. `apply` also receives
/// the saved routing so it can mark the owner's shapes.
fn with_footprint<R>(
    guid: u64,
    entry: &'static str,
    apply: impl FnOnce(
        &mut FootprintState,
        Option<&mut crate::saved_world_routing::SavedWorldRouting>,
    ) -> R,
) -> Lookup<R> {
    let pending = {
        let Ok(mut readers) = READERS.lock() else {
            return Lookup::Absent;
        };
        let Some(reader) = readers.active.as_mut() else {
            return Lookup::Absent;
        };
        if reader.dynamic.contains_key(&guid) {
            *reader.unimplemented.entry(entry).or_default() += 1;
            return Lookup::Unknown;
        }
        let has_component = reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle))
            .is_some_and(|object| object.spatial.footprint);
        if !has_component {
            return Lookup::Absent;
        }
        match reader.footprints.get(&guid) {
            Some(ObjectFootprint::Saved(saved)) => Some(saved.clone()),
            Some(ObjectFootprint::Loaded(_)) => None,
            Some(ObjectFootprint::Unavailable) | None => {
                *reader.unimplemented.entry(entry).or_default() += 1;
                return Lookup::Unknown;
            }
        }
    };
    let loaded = pending.map(|saved| match footprints::load(saved) {
        Ok(Some(state)) => ObjectFootprint::Loaded(state),
        Ok(None) | Err(_) => ObjectFootprint::Unavailable,
    });
    let Ok(mut readers) = READERS.lock() else {
        return Lookup::Absent;
    };
    let Some(reader) = readers.active.as_mut() else {
        return Lookup::Absent;
    };
    if let Some(loaded) = loaded {
        reader.footprints.insert(guid, loaded);
    }
    match reader.footprints.get_mut(&guid) {
        Some(ObjectFootprint::Loaded(state)) => {
            Lookup::Known(apply(state, reader.routing.as_mut()))
        }
        _ => {
            *reader.unimplemented.entry(entry).or_default() += 1;
            Lookup::Unknown
        }
    }
}

/// Marks the owner's saved routing shapes after a footprint change.
fn mark_shapes(
    guid: u64,
    state: &FootprintState,
    routing: Option<&mut crate::saved_world_routing::SavedWorldRouting>,
) {
    if let Some(routing) = routing {
        routing.set_shapes_current(guid, state.matches_saved());
    }
}

/// Applies an enable request and reports whether the managed event is due.
pub(crate) fn enable(guid: u64, name: u32, enable: bool) -> i32 {
    let lookup = with_footprint(guid, ENABLE, |state, routing| {
        let changed = state.enable(name, enable);
        if changed {
            mark_shapes(guid, state, routing);
        }
        changed
    });
    match lookup {
        Lookup::Absent => ENABLE_ABSENT,
        Lookup::Unknown | Lookup::Known(false) => ENABLE_UNCHANGED,
        Lookup::Known(true) => ENABLE_CHANGED,
    }
}

/// Generated import path, which cannot deliver the managed event itself.
pub(crate) fn enable_import(guid: u64, name: u32, enable_area: bool) -> i8 {
    let status = enable(guid, name, enable_area);
    if status == ENABLE_CHANGED {
        super::record_unimplemented(CHANGED_EVENT);
    }
    i8::from(status != ENABLE_ABSENT)
}

pub(crate) fn is_enabled(guid: u64, name: u32) -> i8 {
    match with_footprint(guid, IS_ENABLED, |state, _| state.is_enabled(name)) {
        Lookup::Known(enabled) => i8::from(enabled),
        Lookup::Absent | Lookup::Unknown => 0,
    }
}

pub(crate) fn reset(guid: u64) -> i8 {
    let lookup = with_footprint(guid, RESET, |state, routing| {
        if state.reset() {
            mark_shapes(guid, state, routing);
        }
    });
    i8::from(!matches!(lookup, Lookup::Absent))
}

/// Bridge for the managed enable wrapper, which raises the changed event itself.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_world_enable_footprint(guid: u64, name: u32, enable_area: i32) -> i32 {
    record_native_call("ScriptCore.World", ENABLE, || {
        vec![guid.into(), name.into(), enable_area.into()]
    });
    enable(guid, name, enable_area != 0)
}
