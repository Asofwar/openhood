//! World footprint imports over the saved Footprint components.

use std::collections::HashMap;

use anyhow::{anyhow, Context, Result};
use oh_world::native_objects::NativeWorldPose;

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

/// Lazily resolved footprint state of one saved or created object.
pub(crate) enum ObjectFootprint {
    Saved(SavedFootprint),
    /// A component created with its object, with the OBJK resource keys.
    Created([Option<oh_dbpf::Tgi>; 2]),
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
    /// Read the saved FTPT and RSLT overrides only after the package has
    /// been mounted. This is the first user of the reader's lot cache.
    pub(crate) fn initialize_grid(
        &self,
        package: &oh_dbpf::Package,
        identity: Option<crate::world_name::WorldIdentity>,
    ) -> Result<()> {
        use crate::route_search::{
            planner::world_grid::WorldGrid,
            world::{RouteFilter, SavedSearchWorld},
            world_candidate::WorldSources,
        };

        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        let reader = readers
            .active
            .as_mut()
            .filter(|reader| reader.handle == self.handle)
            .context("saved native reader was unmounted")?;
        let Some(routing) = reader.routing.as_ref() else {
            return Ok(());
        };
        let identity = identity.context("missing water routing world identity")?;
        let ground = |x, z| routing.terrain.height(x, z).ok().map(|h| h as f32);
        let world = SavedSearchWorld::from_routing(
            reader,
            package,
            &reader.routes.cache,
            &ground,
            WorldSources::default(),
            RouteFilter::default(),
            None,
        )
        .context("read water routing lots")?;
        let prepared = WorldGrid::build(&world, identity)?;
        prepared.publish(
            reader
                .routing
                .as_mut()
                .context("missing saved routing world")?,
        );
        Ok(())
    }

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

/// Gives a created object the Footprint component its OBJK lists.
pub(crate) fn set_created(object: super::StagedObject, resources: [Option<oh_dbpf::Tgi>; 2]) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers
        .active
        .as_mut()
        .filter(|reader| reader.handle == object.reader)
    {
        reader
            .footprints
            .insert(object.guid, ObjectFootprint::Created(resources));
    }
}

/// Runs `apply` on the object's footprint state, reading its resources on first use.
///
/// The resources are read without the reader lock. `apply` also receives
/// the saved routing so it can mark the owner's shapes, and answers `None`
/// for a request OpenHood cannot model.
fn with_footprint<R>(
    guid: u64,
    entry: &'static str,
    apply: impl FnOnce(&mut FootprintState, ShapeContext<'_>) -> Option<R>,
) -> Lookup<R> {
    let pending = {
        let Ok(mut readers) = READERS.lock() else {
            return Lookup::Absent;
        };
        let Some(reader) = readers.active.as_mut() else {
            return Lookup::Absent;
        };
        let created = reader.dynamic.contains_key(&guid);
        let has_component = created
            || reader
                .world
                .handle_for_guid(guid)
                .and_then(|handle| reader.world.get(handle))
                .is_some_and(|object| object.spatial.footprint);
        if !has_component {
            return Lookup::Absent;
        }
        match reader.footprints.get(&guid) {
            Some(ObjectFootprint::Saved(saved)) => Some(Err(saved.clone())),
            Some(ObjectFootprint::Created(keys)) => Some(Ok(*keys)),
            Some(ObjectFootprint::Loaded(_)) => None,
            // Every created object records its OBJK component, if any.
            None if created => return Lookup::Absent,
            Some(ObjectFootprint::Unavailable) | None => {
                *reader.unimplemented.entry(entry).or_default() += 1;
                return Lookup::Unknown;
            }
        }
    };
    let loaded = pending.map(|pending| {
        let state = match pending {
            Err(saved) => footprints::load(saved),
            Ok(keys) => footprints::load_created(keys),
        };
        match state {
            Ok(Some(state)) => ObjectFootprint::Loaded(state),
            Ok(None) | Err(_) => ObjectFootprint::Unavailable,
        }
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
    let pose = reader.world.world_pose(guid);
    let created = reader.dynamic.contains_key(&guid);
    let answer = match reader.footprints.get_mut(&guid) {
        Some(ObjectFootprint::Loaded(state)) => apply(
            state,
            ShapeContext {
                routing: reader.routing.as_mut(),
                pose,
                created,
            },
        ),
        _ => None,
    };
    match answer {
        Some(answer) => Lookup::Known(answer),
        None => {
            *reader.unimplemented.entry(entry).or_default() += 1;
            Lookup::Unknown
        }
    }
}

/// Saved routing and the owner's world pose, for rebuilding its outline.
struct ShapeContext<'a> {
    routing: Option<&'a mut crate::saved_world_routing::SavedWorldRouting>,
    pose: Option<NativeWorldPose>,
    /// The owner was created by the scripts. A change to its flags would
    /// reach routing through `0x833560`, which OpenHood does not model for
    /// created objects.
    created: bool,
}

/// Rebuilds the owner's saved routing outline after a footprint change.
///
/// Areas are object-local XZ polygons; an upright pose maps them to world XZ.
fn mark_shapes(guid: u64, state: &FootprintState, context: ShapeContext<'_>) {
    let Some(routing) = context.routing else {
        return;
    };
    let upright = |pose: &NativeWorldPose| {
        let [x, y, z] = pose.up;
        x.abs() < 1e-4 && (y - 1.0).abs() < 1e-4 && z.abs() < 1e-4
    };
    let world = |pose: &NativeWorldPose, saved: bool| -> Vec<Vec<[f32; 2]>> {
        state
            .routing_outlines(saved)
            .into_iter()
            .map(|outline| {
                outline
                    .iter()
                    .map(|&[x, z]| {
                        let [x, _, z] = pose.transform_point([x, 0.0, z]);
                        [x, z]
                    })
                    .collect()
            })
            .collect()
    };
    if state.matches_saved() {
        routing.restore_saved_shapes(guid);
        return;
    }
    match context.pose.filter(upright) {
        Some(pose) => {
            routing.replace_owner_outline(guid, &world(&pose, true), &world(&pose, false));
        }
        None => routing.mark_shapes_stale(guid),
    }
}

/// Applies an enable request and reports whether the managed event is due.
pub(crate) fn enable(guid: u64, name: u32, enable: bool) -> i32 {
    let lookup = with_footprint(guid, ENABLE, |state, context| {
        if context.created && state.enable_changes(name, enable) {
            return None;
        }
        let changed = state.enable(name, enable);
        if changed {
            mark_shapes(guid, state, context);
        }
        Some(changed)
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
    match with_footprint(guid, IS_ENABLED, |state, _| Some(state.is_enabled(name))) {
        Lookup::Known(enabled) => i8::from(enabled),
        Lookup::Absent | Lookup::Unknown => 0,
    }
}

pub(crate) fn reset(guid: u64) -> i8 {
    let lookup = with_footprint(guid, RESET, |state, context| {
        if context.created && state.reset_changes() {
            return None;
        }
        if state.reset() {
            mark_shapes(guid, state, context);
        }
        Some(())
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
