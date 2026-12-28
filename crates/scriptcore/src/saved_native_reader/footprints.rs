//! World footprint imports over the saved Footprint components.

use std::collections::HashMap;

use anyhow::{anyhow, Context, Result};
use oh_world::native_objects::{DynamicContour, DynamicFootprintKind, NativeWorldPose};

use super::{ChangeLog, SavedNativeReader, READERS};
#[cfg(native_stubs)]
use crate::route_search::planner::world_blockers::WaterLinks;
use crate::{
    footprints::{self, FootprintState, SavedFootprint},
    record_native_call,
    saved_world_routing::FloorAreas,
};

pub(crate) mod contains;
mod extents;
pub(crate) mod group;
mod neighbours;
#[cfg(native_stubs)]
pub(in crate::saved_native_reader) mod outdated;
mod overlap;
pub(crate) mod pair;
#[cfg(all(native_stubs, test))]
pub(crate) mod saved_switches;
pub(crate) mod social;
pub(crate) use neighbours::overlapping_objects;
#[cfg(native_stubs)]
pub(in crate::saved_native_reader) use neighbours::scripted;

pub(crate) fn instances<'a>(
    reader: &'a super::Reader,
    object: u64,
    points: &'a [[f32; 2]],
) -> impl Iterator<Item = std::borrow::Cow<'a, [[f32; 2]]>> + 'a {
    with_frames(frames(reader, object), points)
}

/// How far the areas of the object get from it when a single instance of them
/// gets so far.
pub(super) fn reach(reader: &super::Reader, object: u64, own: f32) -> f32 {
    let frames = frames(reader, object);
    if frames.is_empty() {
        return own;
    }
    let distances = frames.iter().map(|frame| frame.reach(own));
    distances.fold(0., f32::max)
}

fn frames(reader: &super::Reader, object: u64) -> &[PlantFrame] {
    reader
        .components
        .get(&object)
        .and_then(|c| c.tree.as_ref()?.footprint.as_deref())
        .unwrap_or_default()
}

pub(super) fn with_frames<'a>(
    frames: &'a [PlantFrame],
    points: &'a [[f32; 2]],
) -> impl Iterator<Item = std::borrow::Cow<'a, [[f32; 2]]>> + 'a {
    frames
        .is_empty()
        .then_some(std::borrow::Cow::Borrowed(points))
        .into_iter()
        .chain(frames.iter().map(move |frame| {
            std::borrow::Cow::Owned(points.iter().map(|&p| frame.project(p)).collect())
        }))
}
pub(crate) use extents::query as extents;
pub(super) use extents::PlantFrame;
pub(crate) use overlap::overlapping_sims;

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
    Created([Option<oh_dbpf::Tgi>; 2], bool),
    Loaded(FootprintState),
    Unavailable,
}

/// The lock lives on the component. A script constructor may set it before
/// any shape exists. Live contours resolve the same lock by owner whenever
/// queried, including after the footprint is registered again.
pub(super) fn bind_lock(reader: &mut super::Reader, guid: u64, created: bool) -> bool {
    let dynamic = reader.dynamic.get(&guid);
    // The same holds for a saved object whose shape is built in play.
    if dynamic.is_none() && super::motion::builds_shape(reader, guid) {
        return true;
    }
    let Some(routing) = reader.routing.as_mut() else {
        return dynamic.is_some();
    };
    if let Some(dynamic) = dynamic {
        // A lot shape of a created object keeps no other link to its lock,
        // and one that is refused may still be built later.
        if routing.stale_shapes().contains(&guid) {
            return routing.blockers.exterior_info(guid).is_none();
        }
        if dynamic.manager.is_none()
            || !routing.has_owner(guid)
            || routing.settled().contains_key(&guid)
        {
            return true;
        }
    }
    reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
        .is_some_and(|object| routing.update_saved_footprint_lock(object.group, guid, created))
}

/// Registration is a component flag. Looking it up doesn't require reading
/// either of the optional shape resources.
pub(super) fn registered(
    reader: &mut super::Reader,
    guid: u64,
    entry: &'static str,
) -> Option<bool> {
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    match reader.footprints.get(&guid) {
        Some(ObjectFootprint::Saved(state)) => Some(state.registered),
        Some(ObjectFootprint::Loaded(state)) => Some(state.registered),
        Some(ObjectFootprint::Created(_, active)) => Some(*active),
        None if !object.spatial.footprint => None,
        None | Some(ObjectFootprint::Unavailable) => {
            super::record_unimplemented_in(reader, entry);
            None
        }
    }
}

/// Hiding flags took the footprint out of the routing world.
pub(super) fn is_hidden(reader: &super::Reader, guid: u64) -> bool {
    let shown = match reader.footprints.get(&guid) {
        Some(ObjectFootprint::Saved(state)) => state.registered,
        Some(ObjectFootprint::Loaded(state)) => state.registered,
        Some(ObjectFootprint::Created(_, active)) => *active,
        None | Some(ObjectFootprint::Unavailable) => true,
    };
    !shown
}

/// Whether the object hangs, at any depth, on a Sim or on an object with
/// Steering. The original keeps such footprints out of the routing world.
pub(super) fn on_carrier(reader: &super::Reader, guid: u64) -> bool {
    let world = &reader.world;
    let parent = |id: u64| {
        let link = world.get(world.handle_for_guid(id)?)?.transform?.parent?;
        world.get(world.handle_for_guid(link.guid)?)
    };
    std::iter::successors(parent(guid), |object| parent(object.guid))
        .any(|object| object.spatial.sim || object.spatial.steering)
}

/// The contour that the scripts put around an object that is no Sim. The
/// original adds it to the areas of the object's footprint.
pub(super) fn object_contour(reader: &super::Reader, guid: u64) -> Option<&DynamicContour> {
    let world = &reader.world;
    let object = world.get(world.handle_for_guid(guid)?)?;
    let contour = world.dynamic_footprint(guid, false)?;
    (!object.spatial.sim).then_some(contour)
}

/// The contour is an area without flag `0x8`.
pub(super) fn is_high(contour: &DynamicContour) -> bool {
    matches!(
        contour.kind,
        DynamicFootprintKind::Discourage {
            high_impassable: true,
            ..
        }
    )
}

pub(super) fn set_registered(reader: &mut super::Reader, guid: u64, enabled: bool) {
    register(reader, guid, enabled, false);
}

/// `anywhere` also registers the footprint outside every lot.
fn register(reader: &mut super::Reader, guid: u64, enabled: bool, anywhere: bool) {
    if registered(reader, guid, "World_ObjectSetHiddenFlags") != Some(!enabled) {
        return;
    }
    match reader.footprints.get_mut(&guid) {
        Some(ObjectFootprint::Saved(state)) => state.registered = enabled,
        Some(ObjectFootprint::Loaded(state)) => state.registered = enabled,
        Some(ObjectFootprint::Created(_, active)) => *active = enabled,
        _ => return,
    }
    reader.touch(guid);
    if reader.unmanaged.contains_key(&guid) {
        return;
    }
    let Some(routing) = reader.routing.as_mut() else {
        return;
    };
    let shaped = routing.has_owner(guid);
    routing.set_footprint_registration(guid, enabled);
    if enabled {
        // A hidden footprint returns where its object stands now.
        super::motion::place_shapes(reader, guid, anywhere);
        super::routes::door_portals::follow(reader, guid, true);
    } else if let Some(pose) = reader.world.transform_pose(guid).filter(|_| shaped) {
        reader
            .shape_poses
            .entry(guid)
            .or_insert(super::motion::ShapePose::at(pose));
    }
}

/// The world-footprint overload also registers objects outside all lots.
/// Resolve FTPT resources through the normal unlocked component read.
pub(crate) fn hidden_with_world(guid: u64, flags: u32) {
    const ENTRY: &str = "World_ObjectSetHiddenFlagsWithWorldFootprint";
    let mount = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(r) = readers.active.as_mut() else {
            return;
        };
        if r.world.set_object_visible(guid, flags & 5 == 0) {
            r.touch(guid);
        }
        let enabled = flags & 2 == 0;
        if registered(r, guid, ENTRY) != Some(!enabled) {
            return;
        }
        register(r, guid, enabled, true);
        if !enabled
            || super::manager_of_object(r, guid) != Some(r.global_object_group)
            || r.routing
                .as_ref()
                .map_or(true, |nav| nav.owner_removed(guid))
        {
            return;
        }
        r.handle
    };
    with_component(
        guid,
        ENTRY,
        |_| true,
        |reader, _| {
            if reader.handle != mount
                || super::manager_of_object(reader, guid) != Some(reader.global_object_group)
            {
                return Some(());
            }
            let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get(&guid) else {
                return None;
            };
            if !state.registered {
                return Some(());
            }
            let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
            let sim = object.spatial.sim;
            let (selector, _) = catalog_shape(object);
            let pose = reader.world.transform_pose(guid)?;
            let contour = object_contour(reader, guid);
            let polygons = exterior_polygons(state, pose, frames(reader, guid), contour);
            let water = world_links(state, world_water(reader, guid));
            let nav = reader.routing.as_mut()?;
            if nav.owner_removed(guid) {
                return Some(());
            }
            nav.register_exterior(guid, (sim, selector), polygons, &water)
                .then_some(())
        },
    );
}

/// The selector that the object's catalog gives its shape, and the shape
/// option for its build categories.
fn catalog_shape(object: &oh_world::native_objects::NativeObjectState) -> (i8, u8) {
    let routing = object
        .catalog
        .filter(|k| k.type_id == oh_formats::types::OBJD)
        .and_then(|k| crate::object_factory::catalog_resource(k).ok().flatten())
        .and_then(|bytes| oh_formats::objd::routing(&bytes).ok());
    routing.map_or((1, 0), |c| {
        let categories = crate::special_lot_placement::CatalogPlacement {
            object_flags: c.object_flags,
            build_categories: c.build_categories,
            ..Default::default()
        }
        .categories();
        let special = c.object_flags & 0x10_0000 != 0 || categories & 0x4000_010a != 0;
        let selector = if special { 9 } else { 1 };
        (selector, u8::from(categories & 0x600 != 0))
    })
}

/// What the shapes of a created object at `pose` are built from, one for each
/// floor with an area that takes part in routing. The `contour` of a script is
/// such an area too. An error when the original's shape is not established.
pub(super) fn first_shapes(
    reader: &super::Reader,
    guid: u64,
    pose: NativeWorldPose,
    lot: u64,
    level: i32,
    contour: Option<&DynamicContour>,
) -> Result<Vec<crate::saved_world_routing::FirstShape>, &'static str> {
    let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get(&guid) else {
        return Err("no_footprint");
    };
    let contour = match contour {
        Some(contour) => Some((contour, contour.level_offset.ok_or("contour_level")?)),
        None => None,
    };
    let mut levels = state.shape_levels();
    levels.extend(contour.map(|(_, level)| level));
    levels.sort_unstable();
    levels.dedup();
    if levels.is_empty() {
        return Ok(Vec::new());
    }
    let object = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
        .ok_or("no_object")?;
    let water = water_bodies(reader, pose, Some((lot, level)))?;
    let (selector, mut options) = catalog_shape(object);
    let bounds = if object.spatial.model {
        super::placement::mounted::model_bounds(reader, object).map_err(|_| "no_box")?
    } else {
        // A plant has no Model component, so its height is not measured.
        None
    };
    if let Some([_, [_, top, _]]) = bounds {
        let package = crate::save_resource_scope::active_package().ok().flatten();
        let package = package.ok_or("no_floor")?;
        let at = pose.position;
        // Beside its lot an object may still have the height that it had there.
        let raised = crate::save_handles::height_above_level_on_lot(&package, lot, at, level)
            .ok()
            .or_else(|| super::slot_links::beside::height(reader, guid, lot))
            .ok_or("no_floor")?;
        let top = top + raised;
        options |= u8::from(top <= 1.54) << 1 | u8::from(top <= 1.9) << 2;
    }
    let copies = frames(reader, guid);
    let shape = |level_offset| {
        let on = level.wrapping_add(i32::from(level_offset));
        let marked = on as u8 == 0 && object.location.is_some_and(|l| l.flags & 0x2000 != 0);
        let mut outlines = state.shape_outlines(false, level_offset).map(|areas| {
            let copied = areas.into_iter().flat_map(|a| with_frames(copies, a));
            copied.map(|points| to_world(pose, &points)).collect()
        });
        if let Some((contour, _)) = contour.filter(|&(_, on)| on == level_offset) {
            let group: &mut Vec<_> = &mut outlines[usize::from(!is_high(contour))];
            group.push(to_world(pose, &contour.points));
        }
        crate::saved_world_routing::FirstShape {
            outlines,
            level_offset,
            selector,
            options: options | u8::from(marked) << 3,
            owner_kind: crate::route_search::planner::world_blockers::ShapeOwner::Object,
            water,
        }
    };
    Ok(levels.into_iter().map(shape).collect())
}

/// The widths of the bodies that a shape has references for. With Island
/// Paradise the original adds references for swimmers and boats to every
/// shape, also to a contour, where the ground floor lies below the sea level.
/// On a `lot` that takes a lot in the sea, which may have raised that floor;
/// outside every lot any place over the sea does. A place that cannot be read
/// counts as dry, an error means unknown widths.
pub(super) fn water_bodies(
    reader: &super::Reader,
    pose: NativeWorldPose,
    lot: Option<(u64, i32)>,
) -> Result<Option<[f32; 5]>, &'static str> {
    let Some(bodies) = crate::resources::water_bodies() else {
        return Ok(None);
    };
    let wet = || {
        let routing = reader.routing.as_ref()?;
        let sea = routing.sea_level?;
        let cache = &reader.routes.cache;
        cache.fill(routing, || {
            crate::save_resource_scope::active_package().ok().flatten()
        });
        let [x, _, z] = pose.position;
        let reaches = lot.map_or(Some(true), |(lot, level)| cache.reaches_water(lot, level));
        Some(reaches? && cache.below_sea(&routing.terrain, routing.extents, sea, [x, z])?)
    };
    match wet() {
        Some(true) => bodies.map(Some).map_err(|()| "water"),
        _ => Ok(None),
    }
}

/// [`water_bodies`] for the shape of an owner outside every lot. Unknown
/// widths leave the shape without the references.
#[cfg(native_stubs)]
pub(super) fn world_water(reader: &super::Reader, guid: u64) -> Option<[f32; 5]> {
    let pose = reader.world.transform_pose(guid)?;
    let widths = water_bodies(reader, pose, None);
    if let Err(cause) = widths {
        super::motion::trace_contour(reader, guid, cause);
    }
    widths.ok().flatten()
}

/// The references of the shape that a footprint has outside every lot.
#[cfg(native_stubs)]
fn world_links(state: &FootprintState, widths: Option<[f32; 5]>) -> WaterLinks {
    let second = |&level: &i8| !state.shape_outlines(false, level)[1].is_empty();
    // A shape in the world joins all floors of the footprint.
    let padded = widths.is_some() && !state.shape_levels().iter().any(second);
    crate::saved_world_routing::water_links(widths, padded)
}

fn to_world(pose: NativeWorldPose, points: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let project = |&[x, z]: &[f32; 2]| {
        let [x, _, z] = pose.transform_point([x, 0., z]);
        [x, z]
    };
    points.iter().map(project).collect()
}

/// Reads the areas of a saved object whose flags nothing has asked for yet.
#[cfg(native_stubs)]
pub(super) fn load_saved(reader: &mut super::Reader, guid: u64) {
    let Some(ObjectFootprint::Saved(saved)) = reader.footprints.get(&guid) else {
        return;
    };
    let Ok(resources) = footprints::read_resources(saved.resources) else {
        return;
    };
    let resources = resources.each_ref().map(Option::as_ref);
    if let Some(state) = FootprintState::new(saved.clone(), resources) {
        reader
            .footprints
            .insert(guid, ObjectFootprint::Loaded(state));
    }
}

/// Has every shape of the object built from its areas from now on. False
/// when they are not readable.
#[cfg(native_stubs)]
pub(super) fn forget_saved_shapes(reader: &mut super::Reader, guid: u64) -> bool {
    load_saved(reader, guid);
    let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get_mut(&guid) else {
        return false;
    };
    state.forget_saved_shapes();
    true
}

/// Reads the areas of a created object that no query needed so far.
///
/// An object that came with a lot from the library has flags stored there. If
/// they belong to other areas than its resource has, the engine takes the
/// flags of the resource. The stairs of such a lot get their areas from the
/// engine, which is not modelled here either for stairs built in play.
pub(super) fn load_created(reader: &mut super::Reader, guid: u64) {
    #[cfg(native_stubs)]
    if reader.dynamic.contains_key(&guid) {
        load_saved(reader, guid);
        if let Some(footprint) = reader.footprints.get_mut(&guid) {
            if let ObjectFootprint::Saved(saved) = footprint {
                *footprint = ObjectFootprint::Created(saved.resources, saved.registered);
            }
        }
    }
    if let Some(ObjectFootprint::Created(keys, active)) = reader.footprints.get(&guid) {
        if let Ok(Some(mut state)) = footprints::load_created(*keys) {
            state.registered = *active;
            reader
                .footprints
                .insert(guid, ObjectFootprint::Loaded(state));
        }
    }
}

/// Registers a moved exterior owner again at its new pose.
pub(super) fn register_moved_exterior(
    routing: &mut crate::saved_world_routing::SavedWorldRouting,
    guid: u64,
    (sim, selector): (bool, i8),
    state: &FootprintState,
    pose: NativeWorldPose,
    copies: &[PlantFrame],
    water: Option<[f32; 5]>,
) -> bool {
    let polygons = exterior_polygons(state, pose, copies, None);
    let water = world_links(state, water);
    routing.register_exterior(guid, (sim, selector), polygons, &water)
}

/// Registers the footprint outside every lot, with the contour of a script.
pub(super) fn register_exterior_contour(
    reader: &mut super::Reader,
    guid: u64,
) -> Result<(), &'static str> {
    let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get(&guid) else {
        return Err("exterior_unloaded");
    };
    let world = &reader.world;
    let object = world
        .handle_for_guid(guid)
        .and_then(|handle| world.get(handle));
    let (selector, _) = catalog_shape(object.ok_or("no_object")?);
    let pose = world.transform_pose(guid).ok_or("no_pose")?;
    let contour = object_contour(reader, guid);
    let polygons = exterior_polygons(state, pose, frames(reader, guid), contour);
    let water = world_links(state, world_water(reader, guid));
    let routing = reader.routing.as_mut().ok_or("no_routing")?;
    // Its shapes on a lot go first.
    if routing.has_saved_shape(guid) {
        routing.clear_lot_shapes(guid)?;
    } else {
        routing.withdraw_created(guid);
    }
    routing
        .register_exterior(guid, (false, selector), polygons, &water)
        .then_some(())
        .ok_or("exterior_register")
}

fn exterior_polygons(
    state: &FootprintState,
    pose: NativeWorldPose,
    copies: &[PlantFrame],
    contour: Option<&DynamicContour>,
) -> Vec<Vec<[f32; 2]>> {
    // The world takes the first group of a shape only.
    let contour = contour.filter(|contour| is_high(contour));
    state
        .placement_outlines(0, 6)
        .flat_map(|(points, ..)| with_frames(copies, points))
        .map(|outline| to_world(pose, &outline))
        .chain(contour.map(|contour| to_world(pose, &contour.points)))
        .collect()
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

/// Runs `apply` on the state that [`with_component`] has read.
///
/// `apply` also receives the saved routing so it can mark the owner's
/// shapes, and answers `None` for a request OpenHood cannot model.
fn with_loaded<R>(
    reader: &mut super::Reader,
    guid: u64,
    apply: impl FnOnce(&mut FootprintState, ShapeContext<'_>) -> Option<R>,
) -> Option<R> {
    let created = reader.dynamic.contains_key(&guid) || super::motion::builds_shape(reader, guid);
    let routing = reader.routing.as_ref();
    let exterior = routing.and_then(|routing| routing.blockers.exterior_info(guid));
    let water = exterior.and_then(|_| world_water(reader, guid));
    let ObjectFootprint::Loaded(state) = reader.footprints.get_mut(&guid)? else {
        return None;
    };
    let copies = reader
        .components
        .get(&guid)
        .and_then(|c| c.tree.as_ref()?.footprint.as_deref())
        .unwrap_or_default();
    let world = &reader.world;
    let sim = world
        .handle_for_guid(guid)
        .and_then(|handle| world.get(handle))
        .is_some_and(|object| object.spatial.sim);
    let contour = world.dynamic_footprint(guid, false).filter(|_| !sim);
    apply(
        state,
        ShapeContext {
            copies,
            exterior,
            water,
            contour,
            routing: reader.routing.as_mut(),
            pose: reader.world.transform_pose(guid),
            shape_pose: reader.shape_poses.get_mut(&guid),
            created,
            revision: &mut reader.query_revision,
            changes: &mut reader.query_changes,
        },
    )
}

/// Runs `apply` on the lane areas of an owner whose areas the engine built,
/// or on none for one without such areas, as a stair.
///
/// The original keeps them in the list of the other areas. They never form
/// its routing shape, so switching one leaves that shape as it is.
fn with_lanes<R>(
    reader: &mut super::Reader,
    guid: u64,
    apply: impl FnOnce(Option<&mut FootprintState>) -> Result<R, &'static str>,
) -> Result<R, &'static str> {
    let Some(ObjectFootprint::Saved(saved)) = reader.footprints.get(&guid) else {
        return Err("unreadable");
    };
    let words = &saved.states[0];
    if words.iter().all(|word| word & 1 == 0) {
        let lot = reader.locations.get(&guid).map(|placed| placed.lot);
        let routing = reader.routing.as_ref();
        let stair = lot
            .zip(routing)
            .and_then(|(lot, r)| r.modular_stair(lot, guid));
        return stair.map_or(Err("unknown_areas"), |_| apply(None));
    }
    // Build/Buy authors the areas anew after an edit, and so does the load of
    // a lot, all of them disabled whatever the saved words say.
    if !reader
        .lanes
        .get(&guid)
        .is_some_and(FootprintState::has_placement_area)
    {
        let mut saved = saved.clone();
        let areas = super::rooms::lane_areas(reader, guid)
            .map_err(|_| "no_slots")?
            .ok_or("unknown_areas")?;
        saved.registered = true;
        saved.states = [areas.iter().map(|area| area.flags).collect(), Vec::new()];
        let areas = oh_formats::footprint::Footprint {
            version: 0,
            areas,
            slots: Vec::new(),
        };
        let lanes = FootprintState::new(saved, [Some(&areas), None]).ok_or("no_slots")?;
        reader.lanes.insert(guid, lanes);
    }
    apply(reader.lanes.get_mut(&guid))
}

/// `OPENHOOD_ROUTE_TRACE` names the switched lane or why nothing was switched.
fn trace_enable(guid: u64, name: u32, enable: bool, result: Result<(), &str>) {
    if std::env::var_os("OPENHOOD_ROUTE_TRACE").is_none() {
        return;
    }
    let catalog = READERS.lock().ok().and_then(|readers| {
        let world = &readers.active.as_ref()?.world;
        let key = world.get(world.handle_for_guid(guid)?)?.catalog?;
        Some(key.instance)
    });
    eprintln!("{}", enable_line(guid, catalog, name, enable, result));
}

fn enable_line(
    guid: u64,
    catalog: Option<u64>,
    name: u32,
    enable: bool,
    result: Result<(), &str>,
) -> String {
    let catalog = catalog.map_or("none".to_owned(), |key| key.to_string());
    let (kind, cause) = match result {
        Ok(()) => ("lane_switched", String::new()),
        Err(cause) => ("enable_refused", format!(" cause={cause}")),
    };
    format!(
        "ROUTE_NOTE stage=footprint {kind}={guid:016X} catalog={catalog} area={name:08X} enable={enable}{cause}"
    )
}

/// Check the required components before looking up resources. Queries
/// that also need the current transform and location read them under the
/// same lock as the loaded outlines. When saved flags cannot be joined,
/// only a geometry query can use the temporary outlines.
fn with_component<R>(
    guid: u64,
    entry: &'static str,
    requires: impl FnOnce(&oh_world::native_objects::NativeObjectState) -> bool,
    apply: impl FnOnce(&mut super::Reader, Option<&FootprintState>) -> Option<R>,
) -> Lookup<R> {
    let (mount, pending) = {
        let Ok(mut readers) = READERS.lock() else {
            return Lookup::Absent;
        };
        let Some(reader) = readers.active.as_mut() else {
            return Lookup::Absent;
        };
        let has_component = reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle))
            .is_some_and(|object| object.spatial.footprint && requires(object));
        if !has_component {
            return Lookup::Absent;
        }
        let pending = match reader.footprints.get(&guid) {
            Some(ObjectFootprint::Saved(saved)) => Some(saved.resources),
            Some(ObjectFootprint::Created(keys, _)) => Some(*keys),
            Some(ObjectFootprint::Loaded(_)) => None,
            Some(ObjectFootprint::Unavailable) | None => {
                *reader.unimplemented.entry(entry).or_default() += 1;
                return Lookup::Unknown;
            }
        };
        (reader.handle, pending)
    };
    let loaded = pending.map(footprints::read_resources);
    let Ok(mut readers) = READERS.lock() else {
        return Lookup::Absent;
    };
    let Some(reader) = readers.active.as_mut().filter(|r| r.handle == mount) else {
        return Lookup::Absent;
    };
    let mut outlines = None;
    if let Some(loaded) = loaded {
        let Some(current) = reader.footprints.get_mut(&guid) else {
            return Lookup::Absent;
        };
        if let Ok(resources) = loaded {
            let resources = resources.each_ref().map(Option::as_ref);
            let state = match current {
                ObjectFootprint::Saved(saved) => {
                    let state = FootprintState::new(saved.clone(), resources);
                    if state.is_none() {
                        // This never replaces the saved flags. A later enable
                        // request must still validate the saved list lengths.
                        outlines = FootprintState::created(saved.resources, resources);
                    }
                    state
                }
                ObjectFootprint::Created(keys, active) => FootprintState::created(*keys, resources)
                    .map(|mut state| {
                        state.registered = *active;
                        state
                    }),
                _ => None,
            };
            if let Some(state) = state {
                *current = ObjectFootprint::Loaded(state);
            }
        } else if !matches!(current, ObjectFootprint::Loaded(_)) {
            *current = ObjectFootprint::Unavailable;
        }
    }
    match apply(reader, outlines.as_ref()) {
        Some(answer) => Lookup::Known(answer),
        None => {
            *reader.unimplemented.entry(entry).or_default() += 1;
            Lookup::Unknown
        }
    }
}

/// Saved routing and the owner's world pose, for rebuilding its outline.
pub(super) struct ShapeContext<'a> {
    pub(super) routing: Option<&'a mut crate::saved_world_routing::SavedWorldRouting>,
    pub(super) pose: Option<NativeWorldPose>,
    /// Where its saved shapes were built and stand, when the owner has moved.
    pub(super) shape_pose: Option<&'a mut super::motion::ShapePose>,
    /// [`super::motion::recarry`] builds the shape anew, as
    /// [`super::motion::builds_shape`] tells.
    pub(super) created: bool,
    /// Changed flags invalidate answers that read them.
    pub(super) revision: &'a mut u64,
    pub(super) changes: &'a mut ChangeLog,
    pub(super) exterior: Option<(bool, i8)>,
    /// [`world_water`] of its shape outside every lot.
    pub(super) water: Option<[f32; 5]>,
    /// As [`object_contour`] tells.
    pub(super) contour: Option<&'a DynamicContour>,
    pub(super) copies: &'a [PlantFrame],
}

/// The changed flags ask for more than new first groups of the saved shapes
/// for the floors `levels`: other areas of the second group or of slots, or a
/// shape for a floor that has none. The game sets such flags while a Sim uses
/// a lane or dives from a board, so that others keep clear.
pub(super) fn needs_new_shapes(state: &FootprintState, levels: &[i8]) -> bool {
    let others = |saved, level| {
        let [_, second, slots] = state.shape_outlines(saved, level);
        [second, slots]
    };
    let changed = |&level: &i8| others(false, level) != others(true, level);
    state.is_outdated() || state.opens_floor_beyond(levels) || levels.iter().any(changed)
}

/// Rebuilds the owner's saved routing outline after a footprint change.
///
/// Areas are object-local XZ polygons; an upright pose maps them to world XZ.
///
/// The outline of an owner that could not be carried is rebuilt as well, but
/// stays unusable until [`super::motion::recarry`] finds a place for it.
pub(super) fn mark_shapes(guid: u64, state: &FootprintState, context: ShapeContext<'_>) {
    *context.revision = context.revision.wrapping_add(1);
    context.changes.note(*context.revision, Some(guid));
    let Some(routing) = context.routing else {
        return;
    };
    if let Some(kind) = context.exterior {
        if let Some(pose) = context.pose {
            routing.register_exterior(
                guid,
                kind,
                exterior_polygons(state, pose, context.copies, context.contour),
                &world_links(state, context.water),
            );
        } else {
            routing.suspend_shapes(guid, None, None);
        }
        return;
    }
    if context.created {
        return;
    }
    if context.contour.is_some() {
        // The next carry builds the areas and the contour together.
        routing.mark_shapes_stale(guid);
        return;
    }
    // The outline is rebuilt on its saved lot and level, and carried from there.
    let settled = routing.settled().get(&guid);
    let settled = settled.is_some_and(|at| !routing.saved_at(guid, at.lot, at.level));
    let uncarried = routing.is_uncarried(guid) || settled;
    let upright = super::motion::upright;
    let levels = routing.shape_levels(guid);
    let world = |pose: &NativeWorldPose, outlines: Vec<&[[f32; 2]]>| -> Vec<Vec<[f32; 2]>> {
        outlines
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
    // The areas reproduce the cached group only at the saved pose.
    let mut shape_pose = context.shape_pose;
    let saved_pose = shape_pose.as_ref().map(|p| p.saved).or(context.pose);
    if state.matches_saved() && saved_pose == context.pose {
        routing.restore_saved_shapes(guid);
        if let Some(shape_pose) = shape_pose.as_mut() {
            shape_pose.registered = shape_pose.saved;
            shape_pose.base = shape_pose.saved;
        }
        if uncarried {
            routing.suspend_shapes(guid, None, None);
        }
        return;
    }
    let left_behind = saved_pose != context.pose && routing.outgrows_carry(guid);
    if left_behind || needs_new_shapes(state, &levels) {
        // The next carry builds them.
        routing.mark_shapes_stale(guid);
        return;
    }
    match (saved_pose.filter(upright), context.pose.filter(upright)) {
        (Some(saved), Some(pose)) => {
            let floors: Vec<_> = levels
                .into_iter()
                .map(|level| {
                    let [first, ..] = state.shape_outlines(false, level);
                    FloorAreas {
                        level,
                        areas: world(&saved, state.floor_outlines(level)),
                        current: world(&pose, first),
                    }
                })
                .collect();
            if routing.replace_owner_outline(guid, &floors) {
                if let Some(shape_pose) = shape_pose.as_mut() {
                    shape_pose.registered = pose;
                    shape_pose.base = pose;
                }
                if uncarried {
                    routing.suspend_shapes(guid, None, None);
                }
            }
        }
        _ => routing.mark_shapes_stale(guid),
    }
}

/// Applies an enable request and reports whether the managed event is due.
pub(crate) fn enable(guid: u64, name: u32, enable: bool) -> i32 {
    let mut cause = "no_state";
    let lookup = with_component(
        guid,
        ENABLE,
        |_| true,
        |reader, engine_built| {
            if engine_built.is_some() {
                let changed = with_lanes(reader, guid, |lanes| {
                    let Some(lanes) = lanes else {
                        return Ok(false);
                    };
                    // As for any object, a name without an area switches none.
                    Ok(lanes.enable(name, enable))
                });
                let changed = changed.map_err(|refused| cause = refused).ok()?;
                if changed {
                    reader.touch(guid);
                }
                return Some((changed, true));
            }
            cause = "unreadable";
            with_loaded(reader, guid, |state, context| {
                let changed = state.enable(name, enable);
                if changed {
                    mark_shapes(guid, state, context);
                }
                Some((changed, false))
            })
        },
    );
    match lookup {
        Lookup::Absent => ENABLE_ABSENT,
        Lookup::Unknown => {
            trace_enable(guid, name, enable, Err(cause));
            ENABLE_UNCHANGED
        }
        Lookup::Known((false, _)) => ENABLE_UNCHANGED,
        Lookup::Known((true, true)) => {
            trace_enable(guid, name, enable, Ok(()));
            ENABLE_CHANGED
        }
        Lookup::Known((true, false)) => {
            super::motion::recarry(guid);
            ENABLE_CHANGED
        }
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
    let lookup = with_component(
        guid,
        IS_ENABLED,
        |_| true,
        |reader, engine_built| {
            if engine_built.is_some() {
                let enabled = |lanes: Option<&mut FootprintState>| {
                    Ok(lanes.is_some_and(|lanes| lanes.is_enabled(name)))
                };
                return with_lanes(reader, guid, enabled).ok();
            }
            with_loaded(reader, guid, |state, _| Some(state.is_enabled(name)))
        },
    );
    match lookup {
        Lookup::Known(enabled) => i8::from(enabled),
        Lookup::Absent | Lookup::Unknown => 0,
    }
}

pub(crate) fn reset(guid: u64) -> i8 {
    let lookup = with_component(
        guid,
        RESET,
        |_| true,
        |reader, engine_built| {
            if engine_built.is_some() {
                let changed = with_lanes(reader, guid, |lanes| {
                    Ok(lanes.is_some_and(FootprintState::reset))
                });
                if changed.ok()? {
                    reader.touch(guid);
                }
                return Some(false);
            }
            with_loaded(reader, guid, |state, context| {
                if state.reset() {
                    mark_shapes(guid, state, context);
                }
                Some(true)
            })
        },
    );
    if !matches!(lookup, Lookup::Known(false)) {
        super::motion::recarry(guid);
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::{
        self as reader, change_footprint_lock as change, footprint_has_lock_key as has,
    };
    use oh_dbpf::Tgi;
    use oh_world::native_objects::{
        appearance::Appearance,
        FootprintLockChange::{Add, Clear, Remove, Set},
        FootprintRouteContext, NativeObjects,
    };

    #[test]
    fn the_trace_names_the_object_the_area_and_the_cause() {
        assert_eq!(
            enable_line(0x1F, Some(2295), 0xAB, true, Err("no_slots")),
            "ROUTE_NOTE stage=footprint enable_refused=000000000000001F catalog=2295 area=000000AB enable=true cause=no_slots"
        );
        assert_eq!(
            enable_line(0x1F, None, 0xAB, false, Ok(())),
            "ROUTE_NOTE stage=footprint lane_switched=000000000000001F catalog=none area=000000AB enable=false"
        );
    }

    fn reserve(keys: Option<[Option<Tgi>; 2]>) -> Result<reader::StagedObject> {
        let catalog = Tgi {
            type_id: oh_formats::types::OBJD,
            group: 0,
            instance: 27,
        };
        reader::stage_object(
            catalog,
            None,
            None,
            keys,
            true,
            Appearance::from_catalog(false, false),
        )
    }

    fn mount() -> Result<SavedNativeReader> {
        SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            Some(crate::saved_world_routing::routing_fixture(0, false)),
        )
    }

    #[test]
    fn constructor_lock_survives_publication_registration_and_lazy_load() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = mount()?;
        let object = reserve(Some([None, None]))?;
        let owner = object.guid;
        change(owner, Add(0, owner));
        change(owner, Add(0, owner));
        assert_eq!(has(owner, 0, owner), 1);
        assert_eq!(has(owner, 1, owner), 0);
        assert!(reader::publish_object(object));
        assert_eq!(reset(owner), 1);
        assert_eq!(
            reader::add_object_to_managers(owner, 71, [2., 0., 4.], [0., 0., 1.]),
            1
        );
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            assert_eq!(registered(reader, owner, IS_ENABLED), Some(true));
            set_registered(reader, owner, false);
            assert_eq!(registered(reader, owner, IS_ENABLED), Some(false));
            set_registered(reader, owner, true);
            let context = FootprintRouteContext {
                special_key: owner,
                ..Default::default()
            };
            assert!(!reader.world.footprint_blocks_category_one(owner, context));
            assert!(reader
                .world
                .footprint_blocks_category_one(owner, Default::default()));
        }
        assert_eq!(has(owner, 0, owner), 1);
        change(owner, Remove(0, owner));
        assert_eq!(has(owner, 0, owner), 0);
        change(owner, Set(1, &[owner, owner]));
        change(owner, Remove(1, owner));
        assert_eq!(has(owner, 1, owner), 1);
        change(owner, Clear);
        assert_eq!(has(owner, 1, owner), 0);
        change(owner, Add(0, owner));
        assert_eq!(reader::destroy_dynamic(owner), Some(true));
        assert_eq!(has(owner, 0, owner), 0);
        assert!(world.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn absent_footprint_and_cancelled_constructor_leave_no_lock() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = mount()?;
        let absent = reserve(None)?;
        change(absent.guid, Add(0, absent.guid));
        change(absent.guid, Set(1, &[0]));
        assert_eq!(has(absent.guid, 0, absent.guid), 0);
        assert_eq!(has(absent.guid, 1, 0), 0);
        let resource = Tgi {
            type_id: oh_formats::footprint::TYPE_ID,
            group: 0,
            instance: 13,
        };
        let object = reserve(Some([Some(resource), None]))?;
        change(object.guid, Set(0, &[0]));
        assert_eq!(has(object.guid, 0, 0), 1);
        reader::rollback_object(object);
        assert_eq!(has(object.guid, 0, 0), 0);
        reader::rollback_object(absent);
        assert!(world.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// A lot shape finds the lock by its owner whenever it is built. A stale
    /// footprint in the world still reports the missing binding.
    #[test]
    fn a_stale_shape_keeps_the_lock_and_only_a_world_footprint_reports_it() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = mount()?;
        let object = reserve(Some([None, None]))?;
        assert!(reader::publish_object(object));
        let with_routing = |edit: &dyn Fn(&mut crate::saved_world_routing::SavedWorldRouting)| {
            let mut readers = READERS.lock().unwrap();
            edit(readers.active.as_mut().unwrap().routing.as_mut().unwrap());
        };
        with_routing(&|routing| routing.mark_shapes_stale(object.guid));
        change(object.guid, Add(0, object.guid));
        assert_eq!(has(object.guid, 0, object.guid), 1);
        assert!(world.unsupported_calls()?.is_empty());

        with_routing(&|routing| {
            let square = vec![[0., 0.], [1., 0.], [1., 1.]];
            assert!(routing.register_exterior(
                object.guid,
                (false, 1),
                vec![square],
                &WaterLinks::default()
            ));
            routing.mark_shapes_stale(object.guid);
        });
        change(object.guid, Add(0, 5));
        assert_eq!(has(object.guid, 0, 5), 1);
        let calls = world.unsupported_calls()?;
        assert_eq!(calls.len(), 1);
        assert_eq!(calls.get("RouteManager_FootprintAddLockKey"), Some(&1));
        Ok(())
    }
}
