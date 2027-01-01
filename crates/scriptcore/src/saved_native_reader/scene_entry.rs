//! Default-scene registration shared by explicit entry and manager addition.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Weak},
};

use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lights::ObjectLights,
    lot::rooms::{classification_key, ExteriorRooms},
};
use oh_world::native_objects::{
    appearance::{METEOR_SHADOW, TRANSPARENT},
    GuidMap, NativeGroupFrame, NativeTransform,
};

use super::{deliver_scene_entry, Reader, SavedPlacedLocation, StagedObject, READERS};
use crate::model_frame::{CreatedModelV1, CreatedModelV4, LotLightV1, SlotModelV1};

pub(crate) struct Receivers {
    pub(crate) realtime: bool,
    pub(crate) sim_pose: bool,
    pub(crate) physics: bool,
    pub(crate) audio: bool,
    pub(crate) effect: bool,
    pub(crate) tree: bool,
    pub(crate) allow_hiding: bool,
    /// The kind the OBJK gives the Model component: see `modes`.
    pub(crate) model_flags: u32,
    /// The light resource that the model names.
    pub(crate) lite: Option<oh_dbpf::Tgi>,
    /// Views of other lots show the object too: see [`kept_afar`].
    pub(crate) stays_afar: bool,
}

/// The Model receiver is already known from the staged appearance.
pub(crate) fn configure(object: StagedObject, receivers: Receivers) -> Result<()> {
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("native reader lock was poisoned"))?;
    let reader = readers
        .active
        .as_mut()
        .filter(|reader| reader.handle == object.reader)
        .context("the catalog object's world has changed")?;
    configure_in(reader, object, receivers)
}

pub(super) fn configure_in(
    reader: &mut Reader,
    object: StagedObject,
    receivers: Receivers,
) -> Result<()> {
    let dynamic = reader
        .dynamic
        .get_mut(&object.guid)
        .filter(|dynamic| !dynamic.published)
        .context("missing catalog object reservation")?;
    ensure!(
        reader.world.handle_for_guid(object.guid) == Some(object.handle)
            && reader.world.configure_dynamic_receivers(
                object.handle,
                // Catalog creation expands the component mask before the
                // script constructor. Transform also requests Audio.
                receivers.audio || dynamic.has_transform,
                receivers.effect,
                receivers.tree,
                receivers.physics
            ),
        "scene receiver reservation changed"
    );
    dynamic.disallow_hiding = !receivers.allow_hiding;
    dynamic.lite = receivers.lite;
    if receivers.stays_afar {
        reader.kept_afar.insert(object.guid);
    }
    if let Some(components) = reader.components.get_mut(&object.guid) {
        components.apply_animation_options(receivers.realtime, receivers.sim_pose);
    }
    if receivers.model_flags != 0 {
        let components = reader.components.entry(object.guid).or_default();
        components
            .transfer
            .get_or_insert_with(Default::default)
            .model_flags = receivers.model_flags;
    }
    if receivers.tree {
        super::lot_state::trees::create(reader, object.guid);
    }
    Ok(())
}

/// Post event 0x0B. The default scene is independent of the object's manager.
/// The caller submits deferred sounds after releasing the reader lock.
pub(super) fn enter(reader: &mut Reader, guid: u64, origin: &'static str) -> Vec<(u32, String)> {
    super::motion::place_created(reader, guid);
    super::routes::door_portals::follow(reader, guid, false);
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
    else {
        return Vec::new();
    };
    let mut spatial = object.spatial;
    spatial.effect |= reader.world.effect(guid).is_some();
    let audio = object.audio;
    let audio_ready =
        !audio || reader.dynamic.contains_key(&guid) || !reader.unmanaged.contains_key(&guid);
    if !deliver_scene_entry(spatial, audio_ready, || {
        reader.world.queue_model_scene_entry(guid)
    }) {
        reader.scene_entries.entry((guid, origin)).or_insert(false);
    }
    if (spatial.model || spatial.tree) && reader.dynamic.contains_key(&guid) {
        let floor = entry_floor(reader, guid);
        if let Some(dynamic) = reader.dynamic.get_mut(&guid) {
            dynamic.scene_floor = floor;
        }
    }
    if let Some(dynamic) = reader
        .dynamic
        .get_mut(&guid)
        .filter(|d| audio && !d.audio_active)
    {
        dynamic.audio_active = true;
        reader.sounds.reactivate(guid);
        return reader
            .sounds
            .pending(guid)
            .map(|(id, name)| (id, name.to_owned()))
            .collect();
    }
    Vec::new()
}

// A manager can register a model before the first Objects_SetPosition. Only
// use an unambiguous floor and room sector, without writing the Location
// component or changing the object's membership in a manager.
fn entry_floor(reader: &Reader, guid: u64) -> Option<([f32; 3], SavedPlacedLocation)> {
    if reader.locations.contains_key(&guid) {
        return None;
    }
    let position = reader.world.world_pose(guid)?.position;
    let manager = reader.dynamic.get(&guid)?.manager;
    let lot = manager
        .filter(|id| reader.lot_ids.contains(id))
        .or_else(|| {
            super::manager_for_position(
                reader.global_object_group,
                &reader.lot_ids,
                reader.routing.as_ref(),
                0,
                position,
            )
            .filter(|id| reader.lot_ids.contains(id))
        })?;
    let (_, placed) = crate::save_handles::dynamic_floor_location(lot, position)?;
    Some((position, placed))
}

pub(super) fn location(reader: &Reader, guid: u64) -> Option<&SavedPlacedLocation> {
    if let Some(placed) = reader.locations.get(&guid) {
        return Some(placed);
    }
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    if object.transform.is_some_and(|t| t.parent.is_some()) {
        let root = super::location_root(reader, object)?;
        return reader.locations.get(&root.guid);
    }
    let dynamic = reader.dynamic.get(&guid)?;
    let (position, placed) = dynamic.scene_floor.as_ref()?;
    (*position == reader.world.world_pose(guid)?.position).then_some(placed)
}

/// Whether an object has a placement of its own on another lot. A new game
/// creates every object of the town and each frame asks about one lot, so this
/// passes over the others with a single lookup. The rest needs [`location`],
/// also what stands outside every lot: that belongs to the view of each.
fn placed_elsewhere(reader: &Reader, guid: u64, lot: u64) -> bool {
    (reader.locations.get(&guid)).is_some_and(|at| at.lot != lot && at.lot != 0)
}

pub(super) fn forget(reader: &mut Reader, guid: u64) {
    reader.scene_media.forget(guid);
    crate::design::forget(guid);
    reader.look_at.forget(guid);
    crate::windows::scene::remove(guid);
    reader.spatial_guids.retain(|&candidate| candidate != guid);
    reader.unmanaged.remove(&guid);
    reader.scene_entries.retain(|(owner, _), _| *owner != guid);
    reader.plant_nodes.remove(&guid);
    reader.prop_origins.remove(&guid);
    reader.kept_afar.remove(&guid);
}

/// A created model only becomes visible once the scene pump consumes its
/// registration and the managed constructor has committed the reservation.
pub(super) fn visible(reader: &Reader, guid: u64) -> bool {
    let visible = reader.world.model_draw_state(guid).map(|node| {
        node.in_default_scene && (!node.hidden || crate::scene_picture::force_visibility())
    });
    match reader.dynamic.get(&guid) {
        Some(object) => object.published && visible == Some(true),
        None => visible.unwrap_or(true),
    }
}

pub(super) fn model_visible(reader: &Reader, guid: u64) -> bool {
    model_present(reader, guid) && opacity(reader, guid) >= TRANSPARENT
}

/// The opacity a view of the lot gives the model. The creation room shows its
/// models at full strength.
pub(super) fn opacity(reader: &Reader, guid: u64) -> f32 {
    if reader.cas_scene.camera() {
        return 1.;
    }
    reader.world.model_opacity(guid).unwrap_or(1.)
}

/// Whether a view of the lot has the model, even if it is transparent.
pub(super) fn model_present(reader: &Reader, guid: u64) -> bool {
    if !reader.cas_scene.world(guid) {
        return false;
    }
    let state = reader.world.model_draw_state(guid);
    if reader.cas_scene.camera() {
        return reader
            .dynamic
            .get(&guid)
            .map_or(true, |object| object.published)
            && !state.is_some_and(|m| m.do_not_draw || m.hidden);
    }
    visible(reader, guid)
        && !reader.hand.hides(guid)
        && super::lot_state::modes::model_visible(reader, guid)
        && !state.is_some_and(|m| m.do_not_draw)
}

/// A CAS room and the models attached to it share a scene-local base plane.
/// They do not need a saved Location or a floor in a lot's spatial index.
pub(super) fn draw_floor(reader: &Reader, guid: u64, lot: u64) -> Option<(i32, i32)> {
    if reader.cas_scene.camera() {
        return reader.cas_scene.world(guid).then_some((0, -1));
    }
    let at = location(reader, guid).filter(|at| at.lot == lot)?;
    Some((at.level, i32::from(at.room.unwrap_or(-1))))
}

/// The floor and the room in which a view of the lot draws an object. A view
/// shows one lot and the world around it, so what stands outside every lot
/// belongs to all of them, on the ground, and so do the buildings and plants of
/// others and the Sims outdoors there. The height is in the pose, not in the floor.
pub(super) fn object_floor(reader: &Reader, guid: u64, lot: u64) -> Option<(i32, i32)> {
    draw_floor(reader, guid, lot).or_else(|| {
        let around = !reader.cas_scene.camera()
            && !reader.unmanaged.contains_key(&guid)
            && (is_outside(reader, guid)
                || kept_elsewhere(reader, guid, lot)
                || sim_elsewhere(reader, guid, lot));
        around.then_some((0, -1))
    })
}

/// Whether the object is a building or landmark, such as the city hall. The
/// distance model of a lot has its walls, roofs and fences but not these. In
/// the installed worlds they have this bit of the saved Model flags, and so do
/// some smaller things. How the catalog sets the bit is
/// unknown, so an object created in play counts only by its catalog record.
fn is_building(object: &crate::saved_world_objects::SavedWorldObject) -> bool {
    const BUILDING: u32 = 1 << 17;
    (object.transfer.as_ref())
        .is_some_and(|model| model.model_flags != u32::MAX && model.model_flags & BUILDING != 0)
}

/// The saved objects that stay in the scene while their lot has only its
/// distance model. Without a catalog record the game does not keep an object.
/// `record` is asked once for each key.
pub(super) fn kept_afar(
    objects: &[crate::saved_world_objects::SavedWorldObject],
    record: impl Fn(Tgi) -> Option<Arc<oh_formats::objd::Object>>,
) -> BTreeSet<u64> {
    let mut known = HashMap::new();
    let mut stays = |key: Tgi| {
        *known.entry(key).or_insert_with(|| {
            record(key).is_some_and(|o| crate::catalog_products::stays_with_distance_model(&o))
        })
    };
    (objects.iter())
        .filter(|object| is_building(object) || object.catalog.is_some_and(&mut stays))
        .map(|object| object.guid)
        .collect()
}

#[cfg(test)]
pub(crate) fn stays_afar(guid: u64) -> bool {
    let readers = READERS.lock().unwrap();
    (readers.active.as_ref()).is_some_and(|reader| reader.kept_afar.contains(&guid))
}

/// Whether the object is a building or plant of a lot other than the one in
/// view.
fn kept_elsewhere(reader: &Reader, guid: u64, lot: u64) -> bool {
    reader.kept_afar.contains(&guid) && placed_elsewhere(reader, guid, lot)
}

/// How far from the camera a view has the Sims of other lots, in meters. The
/// game draws those of the street up to the same distance.
const FARTHEST_SIM: f32 = 1000.;

/// The rooms of each lot that count as outdoors, and the package they are from.
/// A lot whose list cannot be read has none.
#[derive(Default)]
pub(super) struct OutdoorRooms {
    package: Weak<Package>,
    lots: HashMap<u64, Option<ExteriorRooms>>,
}

/// Whether the object is a Sim outdoors on a lot other than the one in view and
/// near the camera, or hangs on one. Whether the original also shows those in
/// the houses is unknown: they are not shown, and neither is one whose room is
/// unknown.
fn sim_elsewhere(reader: &Reader, guid: u64, lot: u64) -> bool {
    let state = |guid| reader.world.get(reader.world.handle_for_guid(guid)?);
    let sim = std::iter::successors(state(guid), |object| state(object.transform?.parent?.guid))
        .take(reader.world.len())
        .find(|object| object.spatial.sim);
    sim.is_some_and(|sim| {
        location(reader, sim.guid).is_some_and(|at| {
            at.lot != lot && at.lot != 0 && is_near(reader, sim.guid) && is_outdoors(reader, at)
        })
    })
}

fn is_near(reader: &Reader, guid: u64) -> bool {
    let eye = super::camera::eye(reader);
    eye.zip(reader.world.world_pose(guid))
        .is_some_and(|(eye, pose)| {
            let apart = |axis: usize| (pose.position[axis] - eye[axis]).powi(2);
            (0..3).map(apart).sum::<f32>() <= FARTHEST_SIM.powi(2)
        })
}

/// Whether the room is the open ground of its lot or one that counts as
/// outdoors, such as a fenced yard.
fn is_outdoors(reader: &Reader, at: &SavedPlacedLocation) -> bool {
    let room = match at.room {
        Some(0) => return true,
        Some(room) if room != -1 => room,
        _ => return false,
    };
    let Ok(Some(package)) = crate::save_resource_scope::active_package() else {
        return false;
    };
    let mut known = reader.outdoor_rooms.borrow_mut();
    if known.package.as_ptr() != Arc::as_ptr(&package) {
        *known = OutdoorRooms {
            package: Arc::downgrade(&package),
            ..OutdoorRooms::default()
        };
    }
    let rooms = known.lots.entry(at.lot).or_insert_with(|| {
        let key = classification_key(at.lot);
        let entry = package.entries().iter().find(|entry| entry.tgi == key)?;
        ExteriorRooms::parse(&package.read(entry).ok()?).ok()
    });
    rooms.as_ref().is_some_and(|rooms| rooms.contains(room))
}

/// Whether the object, or what it hangs on, stands outside every lot. The save
/// writes an empty Location there, and nothing replaces it before the first
/// move. Its group is then the one of the world or another that is no lot, as
/// the trees and fences of a town have. A created object put down there keeps
/// its empty Location, as the kraken does. One that is out of the world stands at the detached position.
fn is_outside(reader: &Reader, guid: u64) -> bool {
    if let Some(at) = location(reader, guid) {
        return at.lot == 0;
    }
    let root = (reader.world.handle_for_guid(guid))
        .and_then(|handle| super::location_root(reader, reader.world.get(handle)?));
    root.is_some_and(|root| {
        let in_world = reader.dynamic.get(&root.guid).map_or(true, |created| {
            let pose = reader.world.world_pose(root.guid);
            created.published && pose.is_some_and(|at| at.position != super::DETACHED_POSITION)
        });
        in_world
            && !reader.unmanaged.contains_key(&root.guid)
            && !reader.lot_ids.contains(&root.group)
            && root.location.is_some_and(super::unplaced_location)
    })
}

/// Whether the object of a saved placement was destroyed or sold. The files of
/// the lot list it for as long as the lot is open.
fn is_gone(reader: &Reader, guid: u64) -> bool {
    reader.world.handle_for_guid(guid).is_none() || reader.tool_history.removed.contains(&guid)
}

/// Whether a saved object is elsewhere than on the lot whose table has its
/// row. That lot draws it no more, the lot it is on now does.
fn left_its_lot(reader: &Reader, guid: u64) -> bool {
    let group = reader.world.saved_group(guid);
    reader.world.is_displaced(guid)
        && !reader.cas_scene.camera()
        && group != Some(reader.global_object_group)
        && location(reader, guid).is_some_and(|at| Some(at.lot) != group)
}

/// The table of a lot can lack the row of an object that stands on it: one
/// that a script has made for a slot stays with the manager that took it, and
/// the save keeps it there. What stands outside every lot is in the table of
/// the world, or in one of a group that is no lot, such as the street lamps.
/// Such objects are shown from their live state.
pub(super) fn find_rows_elsewhere(reader: &mut Reader) {
    let elsewhere: Vec<_> = (reader.world.iter())
        .filter(|object| !object.spatial.sim && (object.spatial.model || object.spatial.tree))
        .map(|object| (object.guid, object.group))
        .filter(|&(guid, group)| {
            match location(reader, guid) {
                Some(at) if at.lot != 0 => at.lot != group,
                // What is out of the world, as in an inventory, has rows too.
                _ => {
                    is_outside(reader, guid)
                        && (reader.world.world_pose(guid))
                            .is_some_and(|pose| pose.position != super::DETACHED_POSITION)
                }
            }
        })
        .collect();
    for (guid, _) in elsewhere {
        reader.world.displace(guid);
    }
}

/// Everything on the lot that lights its rooms or stands in their light, as it
/// is now. The files of the lot only have the state of the save. Lot 0 has the
/// lamps outside every lot, which light no room, so occluders are left out.
pub(crate) fn lights(lot: u64) -> Option<Vec<LotLightV1>> {
    // The transform of an object in the hand is still the one it was taken from.
    let held = crate::user_tools::input::preview_target();
    let mut readers = READERS.lock().ok()?;
    let Some(reader) = &mut readers.active else {
        return Some(Vec::new());
    };
    keep_lot_lites(reader, lot);
    let reader = &*reader;
    let mut created: Vec<_> = (reader.dynamic.iter())
        .filter_map(|(&guid, object)| {
            let lite = object.lite?;
            if placed_elsewhere(reader, guid, lot) && !held.is_some_and(|(_, id, _)| id == guid) {
                return None;
            }
            if lot == 0 && !shines(reader, lite) {
                return None;
            }
            Some((reader.world.handle_for_guid(guid)?, guid, lite))
        })
        .collect();
    created.sort_unstable();
    let created = created.into_iter().map(|(_, guid, lite)| (guid, lite));
    let saved = reader.lot_lites.1.get(&lot).map_or(&[][..], Vec::as_slice);
    // One in the hand may come from another lot.
    let brought = held.and_then(|(_, held, _)| {
        let is_held = |(guid, _): &&(u64, Tgi)| *guid == held;
        let brought = reader.lites.iter().find(is_held)?;
        (!saved.contains(brought)).then_some(*brought)
    });
    let rows = saved.iter().copied().chain(brought).chain(created);
    Some(
        rows.filter_map(|row| light_row(reader, held, lot, row))
            .collect(),
    )
}

/// The light of an object while it is in the scene of `lot`.
fn light_row(
    reader: &Reader,
    held: Option<(u64, u64, NativeTransform)>,
    lot: u64,
    (guid, lite): (u64, Tgi),
) -> Option<LotLightV1> {
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    let dynamic = reader.dynamic.get(&guid);
    if reader.tool_history.removed.contains(&guid) || dynamic.is_some_and(|d| !d.published) {
        return None;
    }
    let held = held.filter(|(_, id, _)| *id == guid && !reader.hand.hides(guid));
    let (level, world) = if let Some((owner, _, pose)) = held {
        if owner != lot {
            return None;
        }
        (preview_floor(reader, guid, lot, &pose).0, axes(&pose))
    } else {
        let saved = || (object.group, object.location.map_or(0, |at| at.level));
        let (on, level) = match location(reader, guid) {
            Some(at) => (at.lot, at.level),
            None if dynamic.is_none() => saved(),
            None => return None,
        };
        // Without a model, leaving the manager is what takes it off the scene.
        let there = match reader.world.model_draw_state(guid) {
            Some(node) => node.in_default_scene,
            None => !reader.unmanaged.contains_key(&guid),
        };
        if on != lot || !there {
            return None;
        }
        // The light hears of a new place from the Transform alone, never from
        // a step of the animation. Otherwise the things a Sim holds would
        // keep the room from its rest.
        let pose = reader.world.transform_pose(guid)?;
        (
            level,
            [pose.x_axis(), pose.up, pose.z_axis(), pose.position],
        )
    };
    let row = LotLightV1 {
        guid,
        lite_instance: lite.instance,
        lite_type: lite.type_id,
        lite_group: lite.group,
        level,
        visible: u32::from(!reader.world.object_hidden(guid)),
        world,
        dimmer: object.lighting_dimmer?,
        color: reader.world.light_color(guid)?,
    };
    let mut values = (row.world.iter().flatten())
        .chain(&row.color)
        .chain([&row.dimmer]);
    values.all(|value| value.is_finite()).then_some(row)
}

/// The town has thousands of lights and this is asked in every frame, so the
/// lot of each is looked up again only after an object changed its place.
fn keep_lot_lites(reader: &mut Reader, lot: u64) {
    let revision = reader.locations.revision();
    if reader.lot_lites.0 != revision {
        reader.lot_lites = (revision, HashMap::new());
    }
    if reader.lot_lites.1.contains_key(&lot) {
        return;
    }
    let there = |&&(guid, _): &&(u64, Tgi)| {
        let on = match reader.locations.get(&guid) {
            Some(at) => Some(at.lot),
            None => {
                let object = reader.world.handle_for_guid(guid);
                object
                    .and_then(|handle| reader.world.get(handle))
                    .map(|object| object.group)
            }
        };
        on == Some(lot)
    };
    let there = reader.lites.iter().filter(there);
    let lites = there.filter(|(_, lite)| lot != 0 || shines(reader, *lite));
    let lites = lites.copied().collect();
    reader.lot_lites.1.insert(lot, lites);
}

/// The lamps of other lots that stand near a lot.
pub(super) struct NearLites {
    lot: u64,
    /// Where the lot is and its size, when that can be read.
    frame: Option<(NativeGroupFrame, [u32; 2])>,
    /// The revision of the locations and the count of created objects.
    seen: Option<(u64, usize)>,
    lites: Vec<(u64, Tgi)>,
}

/// Metres round a lot in which the lamps of other lots are listed. An object
/// takes lamps from its cell of 32 m and the eight round it, so nothing on the
/// lot takes one from farther away. The original has no such limit.
const NEAR: f32 = 64.;

/// The lamps that stand outdoors on the other lots round `lot`, as they are
/// now. They light what stands outdoors: the original does not ask whose lot
/// a lamp is on. A lamp whose room is not known is left out.
pub(crate) fn near_lights(lot: u64) -> Option<Vec<LotLightV1>> {
    let held = crate::user_tools::input::preview_target();
    let known = |reader: &Reader| {
        reader
            .near_lites
            .as_ref()
            .is_some_and(|near| near.lot == lot)
    };
    let kept = READERS.lock().ok()?.active.as_ref().is_some_and(known);
    // It reads the package of the world, so it is asked once for a lot.
    let frame = (!kept).then(|| super::component_queries::known_lot_frame(lot).flatten());
    let mut readers = READERS.lock().ok()?;
    let Some(reader) = &mut readers.active else {
        return Some(Vec::new());
    };
    if let Some(frame) = frame {
        reader.near_lites = Some(NearLites {
            lot,
            frame,
            seen: None,
            lites: Vec::new(),
        });
    }
    keep_near_lites(reader);
    let reader = &*reader;
    let near = reader.near_lites.iter().flat_map(|near| &near.lites);
    let rows = near.filter_map(|&(guid, lite)| {
        let on = location(reader, guid)?.lot;
        light_row(reader, held, on, (guid, lite))
    });
    Some(rows.collect())
}

/// Looks for the lamps near the lot again only after an object changed its
/// place, came or went.
fn keep_near_lites(reader: &mut Reader) {
    let seen = Some((reader.locations.revision(), reader.dynamic.len()));
    let Some(near) = reader.near_lites.as_ref().filter(|near| near.seen != seen) else {
        return;
    };
    let Some((frame, size)) = near.frame else {
        return;
    };
    let lot = near.lot;
    let other = |guid| {
        let at = location(reader, guid);
        at.is_some_and(|at| at.lot != 0 && at.lot != lot && at.room == Some(0))
    };
    let created = reader.dynamic.iter();
    let created = created.filter_map(|(&guid, object)| Some((guid, object.lite?)));
    let saved = reader.lites.iter().copied();
    let (sin, cos) = frame.heading.sin_cos();
    let close = |guid| {
        let [x, _, z] = reader.world.world_pose(guid)?.position;
        let [x, z] = [x - frame.origin[0], z - frame.origin[2]];
        let place = [cos * x - sin * z, sin * x + cos * z];
        let inside = |(at, side): (f32, u32)| (-NEAR..=side as f32 + NEAR).contains(&at);
        Some(place.into_iter().zip(size).all(inside))
    };
    let mut lites: Vec<_> = (saved.chain(created))
        .filter(|&(guid, lite)| other(guid) && close(guid) == Some(true) && shines(reader, lite))
        .filter_map(|(guid, lite)| Some((reader.world.handle_for_guid(guid)?, guid, lite)))
        .collect();
    lites.sort_unstable();
    let lites = lites.into_iter().map(|(_, guid, lite)| (guid, lite));
    let lites = lites.collect();
    if let Some(near) = &mut reader.near_lites {
        (near.seen, near.lites) = (seen, lites);
    }
}

/// The lamps of other lots that light the ground.
pub(super) struct GroundLites {
    lot: u64,
    /// The revision of the locations and the count of created objects.
    seen: (u64, usize),
    lites: Vec<(u64, Tgi)>,
}

/// The lamps on the ground floor of every other lot with a light for the
/// ground, as they are now. The original asks neither for their room nor for
/// the distance: it draws the light of the whole town into the ground.
pub(crate) fn ground_lights(lot: u64) -> Option<Vec<LotLightV1>> {
    let held = crate::user_tools::input::preview_target();
    let mut readers = READERS.lock().ok()?;
    let Some(reader) = &mut readers.active else {
        return Some(Vec::new());
    };
    keep_ground_lites(reader, lot);
    let reader = &*reader;
    let lites = reader.ground_lites.iter().flat_map(|ground| &ground.lites);
    let rows = lites.filter_map(|&(guid, lite)| {
        let on = location(reader, guid)?.lot;
        light_row(reader, held, on, (guid, lite))
    });
    Some(rows.collect())
}

fn keep_ground_lites(reader: &mut Reader, lot: u64) {
    let seen = (reader.locations.revision(), reader.dynamic.len());
    let kept = |ground: &GroundLites| ground.lot == lot && ground.seen == seen;
    if reader.ground_lites.as_ref().is_some_and(kept) {
        return;
    }
    let other = |guid| {
        let at = location(reader, guid);
        at.is_some_and(|at| at.lot != 0 && at.lot != lot && at.level == 0)
    };
    let created = reader.dynamic.iter();
    let created = created.filter_map(|(&guid, object)| Some((guid, object.lite?)));
    let mut lites: Vec<_> = (reader.lites.iter().copied().chain(created))
        .filter(|&(guid, lite)| other(guid) && lights_ground(reader, lite))
        .filter_map(|(guid, lite)| Some((reader.world.handle_for_guid(guid)?, guid, lite)))
        .collect();
    lites.sort_unstable();
    let lites = lites.into_iter().map(|(_, guid, lite)| (guid, lite));
    let lites = lites.collect();
    reader.ground_lites = Some(GroundLites { lot, seen, lites });
}

/// Most objects of a town only have occluders. What cannot be read stays listed.
fn shines(reader: &Reader, lite: Tgi) -> bool {
    *(reader.shining.borrow_mut().entry(lite))
        .or_insert_with(|| lights_of(lite).map_or(true, |lite| !lite.lights.is_empty()))
}

/// Whether an object has a light of the kind that reaches the ground.
fn lights_ground(reader: &Reader, lite: Tgi) -> bool {
    const GROUND_KIND: u32 = 11;
    *(reader.grounding.borrow_mut().entry(lite)).or_insert_with(|| {
        let ground = |lite: ObjectLights| lite.lights.iter().any(|l| l.kind == GROUND_KIND);
        lights_of(lite).is_some_and(ground)
    })
}

fn lights_of(lite: Tgi) -> Option<ObjectLights> {
    let read = |key| crate::resources::installed_bytes(key).ok().flatten();
    // The window looks under the same two groups.
    let group = lite.group ^ 0x0800_0000;
    let other = (lite.group >> 28 == 0).then_some(Tgi { group, ..lite });
    let bytes = read(lite).or_else(|| read(other?))?;
    let graph = oh_formats::rcol::parse(&bytes).ok()?;
    oh_formats::lights::parse_lights(&graph).ok()
}

fn axes(pose: &NativeTransform) -> [[f32; 3]; 4] {
    let axis = |v| oh_world::native_objects::rotate_vector(pose.rotation, v);
    [
        axis([1., 0., 0.]),
        axis([0., 1., 0.]),
        axis([0., 0., 1.]),
        pose.position,
    ]
}

/// The level and the room under an object in the hand.
fn preview_floor(
    reader: &Reader,
    guid: u64,
    lot: u64,
    pose: &NativeTransform,
) -> (i32, Option<i16>) {
    pose.parent
        .and_then(|parent| location(reader, parent.guid))
        .map(|l| (l.level, l.room))
        .or_else(|| {
            crate::save_handles::dynamic_floor_location(lot, pose.position)
                .map(|(_, l)| (l.level, l.room))
        })
        .or_else(|| location(reader, guid).map(|l| (l.level, l.room)))
        .unwrap_or((0, None))
}

/// The saved models a view of the lot leaves out: hidden ones and those whose
/// object is gone or on another lot.
pub(crate) fn suppressed_models(owners: &[u64]) -> Option<Vec<u64>> {
    let readers = READERS.lock().ok()?;
    let Some(reader) = &readers.active else {
        return Some(Vec::new());
    };
    Some(
        owners
            .iter()
            .copied()
            .filter(|&guid| {
                is_gone(reader, guid) || left_its_lot(reader, guid) || !model_visible(reader, guid)
            })
            .collect(),
    )
}

/// The half-transparent models. One that never fades is drawn solid until it
/// becomes transparent, but still passes its opacity on.
pub(crate) fn faded_models(
    owners: &[u64],
) -> Option<Vec<crate::model_frame::materials::FadedModelV1>> {
    let readers = READERS.lock().ok()?;
    let Some(reader) = &readers.active else {
        return Some(Vec::new());
    };
    Some(
        owners
            .iter()
            .filter(|&&guid| {
                !reader
                    .world
                    .model_draw_state(guid)
                    .is_some_and(|m| m.never_fade)
            })
            .map(|&guid| crate::model_frame::materials::FadedModelV1 {
                guid,
                opacity: opacity(reader, guid),
            })
            .filter(|model| (TRANSPARENT..1.).contains(&model.opacity))
            .collect(),
    )
}

pub(crate) fn particle_jet(guid: u64) -> crate::model_frame::ParticleJetFrameV1 {
    let seconds = crate::game_time::shader_seconds();
    let rate = READERS.lock().ok().and_then(|readers| {
        readers
            .active
            .as_ref()?
            .world
            .model_draw_state(guid)?
            .jet_rate()
    });
    crate::model_frame::ParticleJetFrameV1 {
        seconds,
        enabled: u32::from(rate.is_some()),
        control: rate.map_or([0.; 4], |r| r.control()),
    }
}

pub(crate) fn geometry_states(
    owners: &[u64],
) -> Option<Vec<crate::model_frame::materials::GeometryStateV1>> {
    let readers = READERS.lock().ok()?;
    let Some(reader) = &readers.active else {
        return Some(Vec::new());
    };
    let rows = crate::model_frame::materials::collect_geometry(owners, |guid| {
        reader.world.model_draw_state(guid)
    });
    Some(rows)
}

pub(crate) fn material_states(
    owners: &[u64],
) -> Option<Vec<crate::model_frame::materials::GeometryStateV1>> {
    let readers = READERS.lock().ok()?;
    let Some(reader) = &readers.active else {
        return Some(Vec::new());
    };
    let rows = crate::model_frame::materials::collect_states(owners, |guid| {
        reader.world.model_draw_state(guid)
    });
    Some(rows)
}

pub(crate) fn object_materials(
    owners: &[u64],
) -> Option<Vec<crate::model_frame::materials::ObjectMaterialV1>> {
    let readers = READERS.lock().ok()?;
    let Some(reader) = &readers.active else {
        return Some(Vec::new());
    };
    let mut rows =
        crate::model_frame::materials::collect(owners, |guid| reader.world.model_draw_state(guid))?;
    drop(readers);
    // Zero LOD binds the composed preset to recolourable model parts.
    rows.extend(
        crate::design::object_textures(owners)
            .into_iter()
            .map(
                |(guid, key)| crate::model_frame::materials::ObjectMaterialV1 {
                    guid,
                    lod_type: 0,
                    lod_group: 0,
                    lod_instance: 0,
                    mesh_group: 0,
                    diffuse_type: key.type_id,
                    diffuse_group: key.group,
                    diffuse_instance: key.instance,
                },
            ),
    );
    Some(rows)
}

pub(crate) fn object_overlays(
    owners: &[u64],
) -> Option<Vec<crate::model_frame::materials::ObjectOverlayV1>> {
    let readers = READERS.lock().ok()?;
    let Some(reader) = &readers.active else {
        return Some(Vec::new());
    };
    crate::model_frame::materials::collect_overlays(owners, |guid| {
        reader.world.model_draw_state(guid)
    })
}

/// Every plant after the first of a tree is a scene node of its own and needs
/// a handle that no object has. The files of the lot do not have the plants
/// that joined a saved tree in play, and no view has the files of other lots.
fn number_plants(reader: &mut Reader, owners: impl Iterator<Item = u64>) -> Option<()> {
    for guid in owners {
        let plants = (reader.components.get(&guid)).and_then(|c| c.transfer.as_ref());
        let count = plants.map_or(0, |extras| extras.plants.len());
        let count = u32::try_from(count.saturating_sub(1)).unwrap_or(u32::MAX);
        let known = reader.plant_nodes.get(&guid).map_or(0, |&(_, count)| count);
        if count > known && reader.world.handle_for_guid(guid).is_some() {
            let first = reader.world.reserve_scene_nodes(count)?;
            reader.plant_nodes.insert(guid, (first, count));
        }
    }
    Some(())
}

/// The plants of a tree as nodes of their own. Their owner takes
/// every click and every script call.
fn plant_nodes(reader: &Reader, owner: CreatedModelV4) -> Option<Vec<CreatedModelV4>> {
    let guid = owner.model.guid;
    let [right, up, forward, at] = owner.model.world;
    let stand = [(right, 0.), (up, 0.), (forward, 0.), (at, 1.)];
    let stand = stand.map(|([x, y, z], w)| [x, y, z, w]);
    let (key, plants) = super::lot_state::trees::plants(reader, guid, stand)?;
    let first = reader.plant_nodes.get(&guid).map_or(0, |&(first, _)| first);
    let node = |(index, (columns, size)): (u32, ([[f32; 4]; 4], f32))| {
        let column = |i: usize, scale: f32| [0, 1, 2].map(|axis| columns[i][axis] * scale);
        CreatedModelV4 {
            model: CreatedModelV1 {
                handle: match index {
                    0 => owner.model.handle,
                    _ => first + index - 1,
                },
                type_id: key.type_id,
                group: key.group,
                instance: key.instance,
                world: [
                    column(0, size),
                    column(1, size),
                    column(2, size),
                    column(3, 1.),
                ],
                ..owner.model
            },
            ..owner
        }
    };
    Some((0..).zip(plants).map(node).collect())
}

type Plant = ([[f32; 4]; 4], f32);
type Preview = (u64, NativeTransform);

/// The rows of saved objects from the last frames. A town has thousands of
/// plants that stand still. The world names each object that changed, and what
/// the reader adds to a row is compared. Everything that depends on more, such
/// as the camera, a parent or the clock, is made again in each frame.
#[derive(Default)]
pub(super) struct SavedRows {
    view: Option<View>,
    drawn: (u64, u64),
    rows: GuidMap<SavedRow>,
    /// How many rows the last frame had, for the room of the next list.
    shown: usize,
    #[cfg(test)]
    pub(super) built: usize,
}

/// What the rows of all objects depend on.
#[derive(PartialEq)]
struct View {
    lot: u64,
    lots: BTreeSet<u64>,
    forced: bool,
}

struct SavedRow {
    placed: Option<(u64, i32, Option<i16>)>,
    tree: Option<Tgi>,
    plants: Vec<Plant>,
    nodes: Vec<CreatedModelV4>,
}

/// What the reader has of a saved object that stands as the world says.
struct Standing<'a> {
    placed: Option<(u64, i32, Option<i16>)>,
    tree: Option<Tgi>,
    plants: &'a [Plant],
}

impl<'a> Standing<'a> {
    /// `None` for an object whose row can change by itself.
    fn of(reader: &'a Reader, guid: u64) -> Option<Self> {
        if reader.dynamic.contains_key(&guid)
            || reader.hand.hides(guid)
            || reader.unmanaged.contains_key(&guid)
            || reader.tool_history.removed.contains(&guid)
            || !reader.cas_scene.world(guid)
        {
            return None;
        }
        let components = reader.components.get(&guid);
        let extras = components.and_then(|c| c.transfer.as_ref());
        if extras.is_some_and(|e| super::lot_state::modes::is_debug(e.model_flags)) {
            return None;
        }
        Some(Self {
            placed: (reader.locations.get(&guid)).map(|at| (at.lot, at.level, at.room)),
            tree: components
                .and_then(|c| c.tree.as_ref())
                .map(|tree| tree.key),
            plants: extras.map_or(&[], |extras| &extras.plants),
        })
    }

    /// Whether nothing but this and the object itself is in the row.
    fn is_all(&self, reader: &Reader, guid: u64) -> bool {
        let Some(object) = (reader.world.handle_for_guid(guid)).and_then(|h| reader.world.get(h))
        else {
            return false;
        };
        let meteor = (reader.world.model_draw_state(guid))
            .is_some_and(|state| state.visual_overrides.contains_key(&METEOR_SHADOW));
        let named = self.tree.is_some()
            || !object.spatial.tree
            || object
                .visual
                .as_ref()
                .is_some_and(super::lot_state::trees::is_plant);
        !object.spatial.sim
            && object.transform.is_some_and(|pose| pose.parent.is_none())
            && !meteor
            && named
    }
}

impl SavedRows {
    /// Forgets the rows of a different view and of the objects that changed.
    fn follow(&mut self, reader: &Reader, lot: u64) {
        let same = self.view.as_ref().is_some_and(|view| {
            view.lot == lot
                && view.forced == crate::scene_picture::force_visibility()
                && view.lots == reader.lot_ids
        });
        match reader.world.drawn_since(self.drawn).filter(|_| same) {
            Some(changed) => {
                for guid in changed {
                    self.rows.remove(&guid);
                }
            }
            None => {
                self.rows.clear();
                self.view = Some(View {
                    lot,
                    lots: reader.lot_ids.clone(),
                    forced: crate::scene_picture::force_visibility(),
                });
            }
        }
        self.drawn = reader.world.drawn();
    }

    fn holds(&self, reader: &Reader, guid: u64) -> bool {
        self.rows.get(&guid).is_some_and(|row| {
            Standing::of(reader, guid).is_some_and(|now| {
                row.placed == now.placed && row.tree == now.tree && row.plants == now.plants
            })
        })
    }

    fn keep(&mut self, reader: &Reader, guid: u64, nodes: &[CreatedModelV4]) {
        let standing = Standing::of(reader, guid).filter(|now| now.is_all(reader, guid));
        if let Some(now) = standing {
            let row = SavedRow {
                placed: now.placed,
                tree: now.tree,
                plants: now.plants.to_vec(),
                nodes: nodes.to_vec(),
            };
            self.rows.insert(guid, row);
        }
    }
}

pub(crate) fn frame(lot: u64) -> Option<Vec<CreatedModelV4>> {
    let now = crate::game_time::shader_seconds();
    let preview = crate::user_tools::input::preview_target().filter(|(owner, ..)| *owner == lot);
    let mut readers = READERS.lock().ok()?;
    let Some(reader) = &mut readers.active else {
        return Some(Vec::new());
    };
    let cas = reader.cas_scene.camera();
    let preview = (preview.filter(|_| !cas)).map(|(_, id, pose)| (id, pose));
    let previewed = |guid: u64| preview.as_ref().is_some_and(|(id, _)| *id == guid);
    let mut saved = std::mem::take(&mut reader.saved_rows);
    if !cas {
        saved.follow(reader, lot);
    }
    let mut owners = reader
        .dynamic
        .keys()
        .copied()
        .chain(reader.world.displaced())
        .chain(
            (preview.iter().map(|(id, _)| *id))
                .filter(|id| !reader.dynamic.contains_key(id) && !reader.world.is_displaced(*id)),
        )
        .filter(|&guid| !placed_elsewhere(reader, guid, lot) || previewed(guid) || cas)
        // The view of its own lot has the row of the object. The filter
        // above has left out all of these, also one that was moved.
        .chain(
            (reader.kept_afar.iter().copied())
                .filter(|&guid| placed_elsewhere(reader, guid, lot) && !previewed(guid)),
        )
        .map(|guid| {
            let held = !cas && !previewed(guid) && saved.holds(reader, guid);
            (guid, held)
        })
        .collect::<Vec<_>>();
    owners.sort_by_key(|&(guid, _)| guid);
    let unheld = owners.iter().filter(|(_, held)| !held);
    number_plants(reader, unheld.map(|&(guid, _)| guid))?;
    let mut nodes = Vec::with_capacity(saved.shown);
    for &(guid, held) in &owners {
        if held {
            nodes.extend_from_slice(&saved.rows[&guid].nodes);
            continue;
        }
        #[cfg(test)]
        {
            saved.built += 1;
        }
        let rows = rows_of(reader, guid, lot, preview.as_ref(), now).unwrap_or_default();
        if !cas && !previewed(guid) {
            saved.keep(reader, guid, &rows);
        }
        nodes.extend(rows);
    }
    // No test can leave a stale row in the picture.
    #[cfg(test)]
    {
        let rows = |&(guid, _): &(u64, bool)| rows_of(reader, guid, lot, preview.as_ref(), now);
        let fresh: Vec<_> = owners.iter().filter_map(rows).flatten().collect();
        assert_eq!(nodes, fresh, "a stale row");
    }
    saved.shown = nodes.len();
    reader.saved_rows = saved;
    Some(nodes)
}

/// The rows of one object in the view of the lot. What they depend on besides
/// the object itself belongs to [`Standing`] or [`View`].
fn rows_of(
    reader: &Reader,
    guid: u64,
    lot: u64,
    preview: Option<&Preview>,
    now: f32,
) -> Option<Vec<CreatedModelV4>> {
    let handle = reader.world.handle_for_guid(guid)?;
    let object = reader.world.get(handle)?;
    // A tree has a Tree component instead of a Model.
    let tree = object.spatial.tree && !object.spatial.model;
    if object.spatial.sim
        || !(object.spatial.model || tree)
        || reader.tool_history.removed.contains(&guid)
    {
        return None;
    }
    let key = match tree {
        true => object.catalog?,
        false => reader.world.saved_model_source(guid)?,
    };
    let dynamic = reader.dynamic.get(&guid);
    // [`slot_models`] has the saved things on a Sim without a Location.
    if dynamic.is_none() && object.location.is_none() {
        return None;
    }
    let (world, level, room) = if let Some((_, pose)) = preview.filter(|(id, _)| *id == guid) {
        // A newly bought model is already published but has not entered
        // the lot manager. Render it without registering a footprint.
        if dynamic.is_some_and(|d| !d.published) || reader.hand.hides(guid) {
            return None;
        }
        let (level, room) = preview_floor(reader, guid, lot, pose);
        let world = axes(pose);
        (world, level, i32::from(room.unwrap_or(-1)))
    } else {
        let (level, room) = object_floor(reader, guid, lot)?;
        if !model_visible(reader, guid) {
            return None;
        }
        let pose = reader.world.world_pose(guid)?;
        (
            [pose.x_axis(), pose.up, pose.z_axis(), pose.position],
            level,
            room,
        )
    };
    // Location event 0x11 copies Location bit 0 to VisualState bit 2.
    let allow_hiding = !dynamic.is_some_and(|d| d.disallow_hiding)
        && object.location.is_some_and(|v| v.flags & 1 != 0);
    let model = CreatedModelV1 {
        guid,
        handle,
        instance: key.instance,
        type_id: key.type_id,
        group: key.group,
        level,
        room,
        allow_hiding: u32::from(allow_hiding),
        world,
    };
    let shadow = reader
        .world
        .model_draw_state(guid)
        .and_then(|state| state.visual_overrides.get(&METEOR_SHADOW))
        .filter(|data| data.len() == 7);
    let mut meteor = [0.; 8];
    if let Some(fields) = shadow {
        meteor[..7].copy_from_slice(fields);
        meteor[7] = now;
    }
    let node = CreatedModelV4 {
        model,
        has_meteor: u32::from(shadow.is_some()),
        meteor,
        catalog_type: object.catalog.map_or(0, |key| key.type_id),
        catalog_group: object.catalog.map_or(0, |key| key.group),
        catalog_instance: object.catalog.map_or(0, |key| key.instance),
        parent: (object.transform)
            .and_then(|pose| pose.parent)
            .map_or(0, |parent| parent.guid),
    };
    let rows = match tree {
        true => plant_nodes(reader, node)?,
        false => vec![node],
    };
    Some(rows)
}

/// A saved child can have neither a Location nor a lot manager. Visit slot
/// links of visible actors on this lot instead of scanning all world objects.
pub(crate) fn slot_models(lot: u64) -> Option<Vec<SlotModelV1>> {
    let shader_seconds = crate::game_time::shader_seconds();
    let readers = READERS.lock().ok()?;
    let mut nodes = Vec::new();
    let Some(reader) = &readers.active else {
        return Some(nodes);
    };
    let world = &reader.world;
    let actors = crate::sim_models::snapshot(reader.handle, |id, _| {
        let (level, _) = object_floor(reader, id, lot)?;
        visible(reader, id).then_some((id, level))
    });
    for (actor, level) in actors {
        for child in world.children(actor) {
            let guid = child.guid;
            if !child.spatial.model || child.spatial.sim || !model_visible(reader, guid) {
                continue;
            }
            let key = match reader.visual_bindings.get(&guid) {
                Some(super::VisualBinding::RefreshPrimary) => child.catalog,
                Some(super::VisualBinding::Unresolved) => None,
                _ => world.saved_model_source(guid),
            };
            let (Some(key), Some(pose)) = (key, world.world_pose(guid)) else {
                continue;
            };
            nodes.push(SlotModelV1 {
                actor,
                guid,
                instance: key.instance,
                type_id: key.type_id,
                group: key.group,
                level,
                argb: world.scene_argb(guid).unwrap_or(u32::MAX),
                shader_seconds,
                world: [pose.x_axis(), pose.up, pose.z_axis(), pose.position],
            });
        }
    }
    Some(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model_frame::oh_saved_visit_model_frame_v1, saved_native_reader as reader};
    use oh_dbpf::Tgi;
    use oh_formats::types;
    use oh_world::native_objects::{appearance::Appearance, NativeObjects};

    fn reserve(effect: bool) -> Result<StagedObject> {
        reserve_kind(effect, 0)
    }

    fn reserve_kind(effect: bool, model_flags: u32) -> Result<StagedObject> {
        let key = Tgi {
            type_id: types::VPXY,
            group: 3,
            instance: 5,
        };
        let catalog = Tgi {
            type_id: types::OBJD,
            ..key
        };
        let appearance = Appearance {
            model_source: Some(key),
            ..Appearance::from_catalog(true, true)
        };
        let object = reader::stage_object(catalog, Some(key), None, None, true, appearance)?;
        configure(
            object,
            Receivers {
                realtime: false,
                sim_pose: false,
                physics: false,
                audio: false,
                effect,
                tree: false,
                allow_hiding: true,
                model_flags,
                lite: None,
                stays_afar: false,
            },
        )?;
        Ok(object)
    }

    fn pump() {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.world.advance_material_blends(0.);
        reader::report_unmanaged(reader);
    }

    #[test]
    fn initial_scene_placement_uses_the_lot_resources_only_at_the_verified_position() -> Result<()>
    {
        use crate::save_resource_scope;
        use oh_dbpf::{Package, PackageWriter};
        use oh_formats::lot;

        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut package = PackageWriter::new();
        let lot = 29;
        // One flat one-tile lot, one layer at world Y=0 and four equal room sectors.
        let mut description = 31_u16.to_le_bytes().to_vec();
        description.extend([0; 44]); // text identifiers, empty name, origin and heading
        description.extend([1_u32, 1].into_iter().flat_map(u32::to_le_bytes));
        description.extend([0; 52]); // level range [0,0], display fields, text and flags
        let height = [1_u32, 2, 2, 1, 0, 0, 0, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        let mut rooms = [1_u32; 4]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        rooms.extend([7_i16; 4].into_iter().flat_map(i16::to_le_bytes));
        package.add(
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: lot,
            },
            &description,
            false,
        )?;
        package.add(lot::floors::height_grid_key(lot), &height, false)?;
        package.add(lot::rooms::definition_key(lot, 2), &rooms, false)?;
        // The rooms the scene draws have their own numbers.
        let mut drawn = rooms[..16].to_vec();
        drawn.extend([5_i16; 4].into_iter().flat_map(i16::to_le_bytes));
        package.add(lot::rooms::definition_key(lot, 0), &drawn, false)?;
        let package = Package::from_bytes(package.finish()?)?;
        // A Location also needs the enclosure map.
        let complete =
            package.with_overlay([(lot::rooms::definition_key(lot, 1), Some(rooms.clone()))])?;
        let undrawn = complete.with_overlay([(lot::rooms::definition_key(lot, 0), None)])?;
        let mount = save_resource_scope::mount_saved_world(package.into(), None, None)?;
        let world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![reader::SavedLotBinding {
                id: lot,
                editable: 1,
                reserved: 0,
            }],
            Default::default(),
            None,
        )?;
        let object = reserve(false)?;
        let position = [0.2, 0., 0.4];
        assert!(reader::publish_object(object));
        assert_eq!(
            reader::add_object_to_managers(object.guid, lot, position, [0., 0., 1.]),
            1
        );
        pump();
        let nodes = frame(lot).unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!((nodes[0].model.level, nodes[0].model.room), (0, 7));
        assert_eq!(nodes[0].model.world[3], position);
        assert_eq!(nodes[0].has_meteor, 0);
        // The viewer finds the walls behind the object by its catalog product.
        assert_eq!(
            (
                nodes[0].catalog_type,
                nodes[0].catalog_group,
                nodes[0].catalog_instance
            ),
            (types::OBJD, 3, 5)
        );
        assert_eq!(
            reader::set_visual_override(object.guid, 1, Some(Some(vec![1.; 6]))),
            1
        );
        // The shadow object stops participating in footprint queries.
        reader::set_object_hidden(object.guid, 2);
        pump();
        let shadow = frame(lot).unwrap()[0];
        assert_eq!(shadow.has_meteor, 1);
        assert_eq!(shadow.meteor[1..7], [1.; 6]);
        assert_eq!(reader::object_remove_visual_override(object.guid, 1), 1);
        assert_eq!(nodes, frame(lot).unwrap());
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            assert!(!reader.locations.contains_key(&object.guid));
            assert!(reader
                .world
                .set_dynamic_position(object.handle, [0.2, 1., 0.4]));
        }
        assert!(frame(lot).unwrap().is_empty());
        reader::add_object_to_scene(object.guid);
        pump();
        assert!(frame(lot).unwrap().is_empty());
        assert_eq!(reader::destroy_dynamic(object.guid), Some(true));

        // Entering the manager locates the object and tells its script.
        drop(mount);
        let mount = save_resource_scope::mount_saved_world(complete.into(), None, None)?;
        let object = reserve(false)?;
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader::location_events::start(reader);
            let dynamic = reader.dynamic.get_mut(&object.guid).unwrap();
            dynamic.script = Some(reader::CreatedScript {
                class_name: "Fixture.Object".into(),
                allow_catalog_class_update: false,
            });
        }
        assert!(reader::publish_object(object));
        assert_eq!(
            reader::add_object_to_managers(object.guid, lot, position, [0., 0., 1.]),
            1
        );
        assert_eq!(reader::object_location(object.guid), Some((lot, 0, 7)));
        let update =
            reader::location_events::next(READERS.lock().unwrap().active.as_mut().unwrap());
        assert_eq!(
            update.map(|u| (u.object, u.lot, u.level, u.room)),
            Some((object.guid, lot, 0, 7))
        );
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        for (kind, room) in [(0, 5), (1, 5), (2, 5), (3, 7), (4, 5)] {
            reader::world_weather::marker(reader, object.guid, kind, true);
            assert_eq!(
                reader.room_markers.rooms(kind, lot),
                Some(&[room].into()),
                "marker kind {kind}"
            );
        }
        drop(readers);
        let refused = || {
            let calls = world.unsupported_calls()?;
            anyhow::Ok(calls.contains_key("World_SetRoomMarkerSeed"))
        };
        assert!(!refused()?);

        // Without the rooms of the scene the marker is refused by name.
        drop(mount);
        let _mount = save_resource_scope::mount_saved_world(undrawn.into(), None, None)?;
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader::world_weather::marker(reader, object.guid, 0, true);
        }
        assert!(refused()?);
        Ok(())
    }

    /// Where [`planted`] puts the owner of the plants.
    const PLANTED_AT: [f32; 3] = [5., 2., 3.];

    /// A world with two lots and, on the first, a created tree of two plants
    /// that has not entered the scene yet.
    fn planted(
        [lot, other]: [u64; 2],
        stays_afar: bool,
    ) -> Result<(reader::SavedNativeReader, StagedObject)> {
        use oh_formats::lot::{PlantGroup, PlantInstance};
        let binding = |id| reader::SavedLotBinding {
            id,
            editable: 1,
            reserved: 0,
        };
        let world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![binding(lot), binding(other)],
            Default::default(),
            None,
        )?;
        let catalog = Tgi {
            type_id: types::OBJD,
            group: 3,
            instance: 5,
        };
        let appearance = Appearance::from_catalog(false, true);
        let tree = reader::stage_object(catalog, None, None, None, true, appearance)?;
        let receivers = Receivers {
            realtime: false,
            sim_pose: false,
            physics: false,
            audio: false,
            effect: false,
            tree: true,
            allow_hiding: true,
            model_flags: 0,
            lite: None,
            stays_afar,
        };
        configure(tree, receivers)?;
        assert!(reader::publish_object(tree));
        let guid = tree.guid;
        let stand = |x: f32| {
            let axis = |i| std::array::from_fn(|j| f32::from(u8::from(i == j)));
            [axis(0), axis(1), axis(2), [x, 2., 3., 1.]]
        };
        let plants = vec![(stand(4.), 1.5), (stand(6.), 0.5)];
        let group = PlantGroup {
            model: catalog,
            object_id_low: guid as u32,
            instances: (plants.iter())
                .map(|&(columns, instance_factor)| PlantInstance {
                    columns,
                    instance_factor,
                })
                .collect(),
        };
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        // The owner stands a metre away from the matrices of the file.
        assert!(reader.world.set_dynamic_position(tree.handle, PLANTED_AT));
        let components = reader.components.entry(guid).or_default();
        let shape = reader::route_candidates::Tree::from_group(&group);
        components.tree = Some(Box::new(shape));
        components
            .transfer
            .get_or_insert_with(Default::default)
            .plants = plants;
        reader.locations.insert(
            guid,
            SavedPlacedLocation {
                lot,
                level: 0,
                room: None,
            },
        );
        drop(readers);
        Ok((world, tree))
    }

    /// A library lot has a tree object for a whole group of plants.
    #[test]
    fn a_created_tree_brings_all_its_plants_to_the_scene_and_takes_them_away() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lot = 29;
        let (world, tree) = planted([lot, 30], false)?;
        let (guid, moved) = (tree.guid, PLANTED_AT);
        pump();
        assert!(
            frame(lot).unwrap().is_empty(),
            "drawn before its scene entry"
        );

        reader::add_object_to_scene(guid);
        pump();
        let nodes = frame(lot).unwrap();
        let seen: Vec<_> = (nodes.iter())
            .map(|node| (node.model.guid, node.model.world[3], node.model.world[0][0]))
            .collect();
        assert_eq!(seen, [(guid, moved, 1.5), (guid, [7., 2., 3.], 0.5)]);
        assert!((nodes.iter()).all(|node| node.model.type_id == types::SPT2));
        assert_ne!(nodes[0].model.handle, nodes[1].model.handle);
        assert_eq!(frame(lot).unwrap(), nodes, "the nodes keep their handles");
        assert!(world.unsupported_calls()?.is_empty());

        reader::set_object_hidden(guid, 1);
        pump();
        assert!(frame(lot).unwrap().is_empty(), "drawn while hidden");
        reader::set_object_hidden(guid, 0);
        pump();
        assert_eq!(frame(lot).unwrap().len(), 2);
        assert_eq!(reader::destroy_dynamic(guid), Some(true));
        assert!(frame(lot).unwrap().is_empty());
        let readers = READERS.lock().unwrap();
        assert!(readers.active.as_ref().unwrap().plant_nodes.is_empty());
        Ok(())
    }

    /// The view of a lot also has the plants that were planted in play on other
    /// lots, and copies of them, each plant once and with a handle of its own.
    #[test]
    fn a_plant_created_in_play_is_in_the_view_of_other_lots_until_it_is_gone() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (lot, other) = (29, 30);
        let seen = |lot| -> Vec<_> {
            let nodes = frame(lot).unwrap();
            let handles: BTreeSet<_> = nodes.iter().map(|node| node.model.handle).collect();
            assert_eq!(handles.len(), nodes.len(), "two plants share a handle");
            assert!(!handles.contains(&0));
            nodes.iter().map(|node| node.model.guid).collect()
        };
        let kept = || {
            let readers = READERS.lock().unwrap();
            readers.active.as_ref().unwrap().kept_afar.clone()
        };

        let (world, tree) = planted([lot, other], true)?;
        let guid = tree.guid;
        reader::add_object_to_scene(guid);
        pump();
        assert_eq!(seen(other), [guid; 2]);
        assert_eq!(seen(lot), [guid; 2]);
        // On another lot it is still in both views.
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.locations.insert(
                guid,
                SavedPlacedLocation {
                    lot: other,
                    level: 0,
                    room: None,
                },
            );
        }
        assert_eq!(seen(other), [guid; 2]);
        assert_eq!(seen(lot), [guid; 2]);

        // Build mode replaces a group by copies of it, one for each plant.
        let copy = reader::object_clone::Preview::new(guid).unwrap();
        assert_eq!(kept(), BTreeSet::from([guid, copy.guid()]));
        assert_eq!(reader::destroy_dynamic(guid), Some(true));
        assert_eq!(kept(), BTreeSet::from([copy.guid()]));
        drop(copy);
        assert!(kept().is_empty());
        assert!(seen(lot).is_empty() && seen(other).is_empty());
        drop(world);

        // What the catalog does not keep is only in the view of its own lot.
        let (_world, chair) = planted([lot, other], false)?;
        reader::add_object_to_scene(chair.guid);
        pump();
        assert_eq!(seen(lot), [chair.guid; 2]);
        assert!(seen(other).is_empty());
        Ok(())
    }

    /// `modelKey` in the creation data sets the key of the Model component
    /// alone. The bounds follow it. The rest still comes from the catalog.
    #[test]
    fn a_model_key_in_the_creation_data_replaces_only_the_model() -> Result<()> {
        use crate::object_factory::tests::{create_entry, creation_data, objk_naming};
        use oh_world::native_objects::appearance::Command;
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = |type_id, group, instance| Tgi {
            type_id,
            group,
            instance,
        };
        let other = key(types::MODL, 1, 77);
        // A VPXY without references that has bounds.
        let mut vpxy = b"VPXY".to_vec();
        for word in [4_u32, 4 + 26, 4] {
            vpxy.extend(word.to_le_bytes());
        }
        vpxy.extend([0, 2]);
        let corners = [-1_f32, 0., -2., 1., 3., 2.];
        vpxy.extend(corners.into_iter().flat_map(f32::to_le_bytes));
        vpxy.extend(0_u32.to_le_bytes());
        let mut package = oh_dbpf::PackageWriter::new();
        package.add(key(types::VPXY, 1, 77), &vpxy, false)?;
        let _mount = crate::save_resource_scope::mount_saved_world(
            oh_dbpf::Package::from_bytes(package.finish()?)?.into(),
            None,
            None,
        )?;
        let world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        let catalog = key(types::MODL, 5, 6);
        let (transform, model) = (0x54CB_7EBB, 0x2954_E734);
        let source = |guid| {
            let readers = READERS.lock().unwrap();
            readers
                .active
                .as_ref()
                .unwrap()
                .world
                .saved_model_source(guid)
        };
        let bytes = |corners: [f32; 6]| corners.map(f32::to_le_bytes).concat();
        let initial = bytes([-0.5, 0., -0.5, 0.5, 1., 0.5]);

        let data = objk_naming(&[transform, model], "modelKey", catalog);
        let plain = create_entry(&data, &[])?.unwrap();
        assert_eq!(source(plain), Some(catalog));

        // A null key is a model component without a model, not a failure
        // and not the model of the catalog.
        let null = key(0, 0, 0);
        let empty = create_entry(&data, &creation_data(&[("modelKey", null)]))?.unwrap();
        assert_eq!(source(empty), None);
        assert_eq!(reader::map_tag::object_box(empty).to_vec(), initial);
        assert_eq!(reader::object_is_valid(empty), 1);
        reader::update_appearance(
            empty,
            Some(Command::Geometry(5)),
            "World_ObjectSetGeometryVisibilityState",
        );

        let named = create_entry(&data, &creation_data(&[("ModelKey", other)]))?.unwrap();
        assert_eq!(source(named), Some(other));
        assert_eq!(reader::map_tag::object_box(named).to_vec(), bytes(corners));
        for guid in [plain, empty, named] {
            assert_eq!(
                reader::thumbnail_source(guid).and_then(|(_, visual)| visual),
                Some(catalog)
            );
        }

        // No component reads the property without a Model component.
        let data = objk_naming(&[transform], "modelKey", catalog);
        let bare = create_entry(&data, &creation_data(&[("modelKey", other)]))?.unwrap();
        assert_eq!(source(bare), None);
        assert!(world.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// The kraken is created out of the world and then put into the open sea.
    #[test]
    fn a_created_object_put_down_outside_every_lot_is_drawn_there() -> Result<()> {
        use crate::object_factory::tests::{create_entry, objk_naming};
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            Some(crate::saved_world_routing::routing_fixture(0, false)),
        )?;
        let model = Tgi {
            type_id: types::MODL,
            group: 5,
            instance: 6,
        };
        let data = objk_naming(&[0x54CB_7EBB, 0x2954_E734], "modelKey", model);
        let kraken = create_entry(&data, &[])?.unwrap();
        let away = crate::saved_native_reader::DETACHED_POSITION;
        let sea = [30., -2., 40.];
        let forward = [0., 0., 1.];
        assert_eq!(reader::add_object_to_managers(kraken, 71, away, forward), 1);
        let drawn = || {
            pump();
            let nodes = frame(9).unwrap();
            let row = |n: &CreatedModelV4| (n.model.guid, n.model.level, n.model.world[3]);
            nodes.iter().map(row).collect::<Vec<_>>()
        };
        assert!(drawn().is_empty(), "out of the world");
        reader::set_object_hidden(kraken, u32::MAX);
        reader::set_object_position(kraken, sea);
        assert!(drawn().is_empty(), "hidden");
        reader::set_object_hidden(kraken, 0);
        assert_eq!(drawn(), [(kraken, 0, sea)]);
        reader::set_object_position(kraken, away);
        assert!(drawn().is_empty(), "taken away again");
        assert!(world.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    #[allow(unsafe_code)]
    fn only_delivered_materials_reach_callbacks_after_unlock() -> Result<()> {
        use crate::model_frame::materials::{oh_saved_visit_object_materials_v1, ObjectMaterialV1};
        use oh_formats::rcol::{MaterialVariant, TextureBinding, DIFFUSE_MAP};
        use oh_world::native_objects::appearance::{CatalogMaterials, Command};
        use oh_world::native_objects::NativeObjectState;
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let guid = (1 << 51) + 8;
        let mut world = NativeObjects::from_saved([NativeObjectState {
            guid,
            group: 1,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: Default::default(),
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: None,
            location: None,
        }])?;
        world.restore_appearance(guid, Appearance::from_saved(Some(0), Some((0, u32::MAX))));
        let _world = reader::SavedNativeReader::mount(
            world,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        let lod = Tgi {
            type_id: types::MLOD,
            group: 3,
            instance: 907,
        };
        {
            let mut readers = READERS.lock().unwrap();
            let world = &mut readers.active.as_mut().unwrap().world;
            world.bind_catalog_materials(
                guid,
                CatalogMaterials {
                    materials: vec![MaterialVariant {
                        lod,
                        group: 4,
                        name: 18,
                        material: Tgi {
                            type_id: types::MATD,
                            ..lod
                        },
                        textures: vec![TextureBinding {
                            parameter: DIFFUSE_MAP,
                            texture: Tgi {
                                type_id: types::DDS,
                                ..lod
                            },
                        }],
                    }]
                    .into(),
                    geometry: Default::default(),
                    base_geometry: Default::default(),
                },
            );
            world.update_appearance(
                guid,
                Command::Material {
                    name: 18,
                    transition: true,
                    duration: 0.,
                },
            );
        }
        assert!(object_materials(&[guid]).unwrap().is_empty());
        pump();
        extern "system" fn receive(context: *mut std::ffi::c_void, _: *const ObjectMaterialV1) {
            // SAFETY: the caller supplies its local flag as context.
            unsafe { *context.cast::<bool>() = READERS.try_lock().is_ok() };
        }
        let mut unlocked = false;
        // SAFETY: this call borrows one GUID and a writable local flag.
        let count = unsafe {
            oh_saved_visit_object_materials_v1(
                &guid,
                1,
                Some(receive),
                (&mut unlocked as *mut bool).cast(),
            )
        };
        assert_eq!(count, 1);
        assert!(unlocked);
        assert_eq!(object_materials(&[guid]).unwrap()[0].mesh_group, 4);
        {
            let mut readers = READERS.lock().unwrap();
            readers.active.as_mut().unwrap().world.update_appearance(
                guid,
                Command::Material {
                    name: 0,
                    transition: true,
                    duration: 0.,
                },
            );
        }
        assert_eq!(object_materials(&[guid]).unwrap().len(), 1);
        pump();
        assert!(object_materials(&[guid]).unwrap().is_empty());
        Ok(())
    }

    #[test]
    fn plain_material_and_absent_geometry_states_need_no_scene_work() -> Result<()> {
        use oh_world::native_objects::appearance::{CatalogMaterials, Command};
        use oh_world::native_objects::NativeObjectState;
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = |guid| NativeObjectState {
            guid,
            group: 1,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: Default::default(),
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: None,
            location: None,
        };
        // A Model without VisualState has no blend weight to start.
        let (model, visual) = ((1 << 51) + 9, (1 << 51) + 10);
        let mut world = NativeObjects::from_saved([state(model), state(visual)])?;
        world.restore_appearance(model, Appearance::from_saved(Some(0), None));
        world.restore_appearance(visual, Appearance::from_saved(Some(0), Some((0, u32::MAX))));
        for guid in [model, visual] {
            world.bind_catalog_materials(
                guid,
                CatalogMaterials {
                    materials: Default::default(),
                    geometry: Default::default(),
                    base_geometry: Default::default(),
                },
            );
        }
        let mounted = reader::SavedNativeReader::mount(
            world,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        assert!(reader::begin_initialization(mounted.handle()));
        // A new name without MTST entries keeps the original materials.
        reader::update_appearance(
            model,
            Some(Command::Material {
                name: 9,
                duration: 0.,
                transition: false,
            }),
            "World_ObjectSetMaterial",
        );
        // A model without geometry groups keeps its original triangles.
        reader::update_appearance(
            visual,
            Some(Command::Geometry(5)),
            "World_ObjectSetGeometryVisibilityState",
        );
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// The scene decodes the textures of a set, the call only looks them up.
    /// So a texture that cannot be decoded does not stop it.
    #[test]
    fn a_material_is_set_without_decoding_its_textures() -> Result<()> {
        use oh_formats::rcol::{MaterialVariant, TextureBinding, DIFFUSE_MAP};
        use oh_world::native_objects::appearance::{CatalogMaterials, Command};
        use oh_world::native_objects::NativeObjectState;
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let texture = Tgi {
            type_id: types::DDS,
            group: 0,
            instance: 5,
        };
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(texture, &[7; 4096], true)?;
        let mut bytes = writer.finish()?;
        let package = oh_dbpf::Package::from_bytes(bytes.clone())?;
        let entry = &package.entries()[0];
        assert!(entry.compressed);
        bytes[entry.offset as usize..][..entry.file_size as usize].fill(0);
        let package = oh_dbpf::Package::from_bytes(bytes)?;
        assert!(package.read(&package.entries()[0]).is_err());
        let _mount = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;

        let guid = (1 << 51) + 12;
        let mut world = NativeObjects::from_saved([NativeObjectState {
            guid,
            group: 1,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: Default::default(),
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: None,
            location: None,
        }])?;
        world.restore_appearance(guid, Appearance::from_saved(Some(0), Some((0, u32::MAX))));
        let variant = |name, texture| MaterialVariant {
            lod: texture,
            group: 0,
            name,
            material: texture,
            textures: vec![TextureBinding {
                parameter: DIFFUSE_MAP,
                texture,
            }],
        };
        world.bind_catalog_materials(
            guid,
            CatalogMaterials {
                materials: vec![variant(18, texture)].into(),
                geometry: Default::default(),
                base_geometry: Default::default(),
            },
        );
        let mounted = reader::SavedNativeReader::mount(
            world,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        assert!(reader::begin_initialization(mounted.handle()));
        let command = Command::Material {
            name: 18,
            duration: 0.,
            transition: true,
        };
        reader::update_appearance(guid, Some(command), "World_ObjectSetMaterial");
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// A meteor chars every Sim it hits, which selects "Burnt" on the Model
    /// component of a Sim. Its look comes from an outfit without such sets.
    #[test]
    fn a_charred_sim_has_no_burnt_look_to_show() -> Result<()> {
        use oh_world::native_objects::appearance::Command;
        use oh_world::native_objects::NativeObjectState;
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = |guid, sim| NativeObjectState {
            guid,
            group: 1,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: oh_world::native_objects::NativeSpatialComponents {
                sim,
                model: true,
                ..Default::default()
            },
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: None,
            location: None,
        };
        let [sim, created, thing, unread] = [1, 2, 3, 4].map(|n| (1_u64 << 51) + n);
        let mut world = NativeObjects::from_saved([
            state(sim, true),
            state(created, true),
            state(thing, false),
            state(unread, false),
        ])?;
        for guid in [sim, created, thing, unread] {
            world.restore_appearance(guid, Appearance::from_saved(Some(0), Some((0, u32::MAX))));
        }
        let mounted = reader::SavedNativeReader::mount(
            world,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        {
            use reader::VisualBinding::{Stored, Unresolved};
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader
                .visual_bindings
                .extend([(sim, Stored), (thing, Stored), (unread, Unresolved)]);
        }
        assert!(reader::begin_initialization(mounted.handle()));
        let burn = |guid, name| {
            let command = Command::Material {
                name,
                duration: 0.,
                transition: true,
            };
            reader::update_appearance(guid, Some(command), "World_ObjectSetMaterial");
        };
        for guid in [sim, created, thing] {
            burn(guid, 18);
            burn(guid, 19);
        }
        assert!(mounted.unsupported_calls()?.is_empty());
        // Which model another object shows is not known.
        burn(unread, 18);
        assert_eq!(mounted.unsupported_calls()?["World_ObjectSetMaterial"], 1);
        Ok(())
    }

    #[test]
    #[allow(unsafe_code)]
    fn scratch_object_delivers_the_texture_pair_and_releases_the_lock() -> Result<()> {
        use crate::model_frame::materials::{oh_saved_visit_object_overlays_v1, ObjectOverlayV1};
        use std::ffi::c_void;

        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        let guid = reserve(false)?.guid;
        let ids = [0, guid, guid];
        reader::scratch_object(0, true);
        reader::scratch_object(guid, true);
        assert!(object_overlays(&ids).unwrap().is_empty());
        pump();
        assert!(object_overlays(&[0]).unwrap().is_empty());

        extern "system" fn receive(context: *mut c_void, row: *const ObjectOverlayV1) {
            if READERS.try_lock().is_ok() {
                // SAFETY: the caller lends an Option and the visitor lends a row.
                unsafe { *context.cast::<Option<ObjectOverlayV1>>() = Some(*row) };
            }
        }
        let mut overlay = None;
        // SAFETY: the ID slice and the output slot outlive this synchronous visit.
        let count = unsafe {
            oh_saved_visit_object_overlays_v1(
                ids.as_ptr(),
                ids.len(),
                Some(receive),
                (&mut overlay as *mut Option<ObjectOverlayV1>).cast(),
            )
        };
        assert_eq!(count, 1);
        assert_eq!(
            overlay,
            Some(ObjectOverlayV1 {
                guid,
                diffuse_type: types::DDS,
                diffuse_group: 0,
                diffuse_instance: 0x338f_4f11_ded1_1442,
                specular_type: types::DDS,
                specular_group: 0,
                specular_instance: 0x338f_4f11_ded1_1455,
                ..Default::default()
            })
        );
        reader::scratch_object(guid, false);
        assert_eq!(object_overlays(&ids).unwrap(), [overlay.unwrap()]);
        pump();
        assert!(object_overlays(&ids).unwrap().is_empty());
        assert!(READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .is_empty());
        Ok(())
    }

    #[test]
    fn meteor_shadow_uses_first_six_values_even_before_manager_registration() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        let object = reserve(false)?;
        let guid = object.guid;
        let effect = || {
            let readers = READERS.lock().unwrap();
            readers
                .active
                .as_ref()
                .unwrap()
                .world
                .model_draw_state(guid)
                .unwrap()
                .visual_overrides
                .get(&0x0954_9326)
                .cloned()
        };
        let set = |values| reader::set_visual_override(guid, 1, Some(Some(values)));
        assert_eq!(set(vec![9.; 10]), 0);
        assert_eq!(reader::set_visual_override(guid, 1, Some(None)), 1);
        assert_eq!(effect(), None);
        assert_eq!(set(vec![1., 2., 3., 4., 5., 6., 7., 8., 9.]), 1);
        let first = effect().expect("meteor shadow not attached");
        assert_eq!(&first[1..], &[1., 2., 3., 4., 5., 6.]);
        assert_eq!(set(vec![12.; 5]), 1);
        assert_eq!(effect(), Some(first));
        assert_eq!(set(vec![11.; 6]), 1);
        assert_eq!(&effect().unwrap()[1..], &[11.; 6]);
        assert_eq!(reader::object_remove_visual_override(guid, 1), 1);
        assert_eq!(effect(), None);
        assert!(READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .is_empty());
        Ok(())
    }

    #[test]
    fn forgetting_an_object_drops_its_pending_entry_and_the_prop_call_that_made_it() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        let guid = reserve(false)?.guid;
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.scene_entries.insert((guid, "Test"), false);
        reader.scene_entries.insert((guid + 1, "Test"), false);
        let origin = reader::sacs::Origin::detached("update", 7, None);
        reader.prop_origins.insert(guid, origin);
        reader.prop_origins.insert(guid + 1, origin);
        forget(reader, guid);
        assert_eq!(
            reader.scene_entries.keys().collect::<Vec<_>>(),
            [&(guid + 1, "Test")]
        );
        assert_eq!(
            reader.prop_origins.keys().collect::<Vec<_>>(),
            [&(guid + 1)]
        );
        Ok(())
    }

    #[test]
    fn jet_rate_validates_arity_and_is_removed_by_both_reset_paths() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        let guid = reserve(false)?.guid;
        let jet = || {
            READERS
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .world
                .model_draw_state(guid)
                .unwrap()
                .jet_rate()
        };
        let set = |values| reader::set_visual_override(guid, 9, Some(values));
        assert_eq!(
            reader::set_visual_override(0, 9, Some(Some(vec![1., 1.]))),
            0
        );
        assert_eq!(set(Some(vec![1., 1.])), 1);
        let first = jet().expect("default rate property");
        assert_eq!(super::particle_jet(guid).enabled, 1);
        assert_eq!(super::particle_jet(guid).control, first.control());
        assert_eq!(super::particle_jet(guid ^ (1 << 40)).enabled, 0);
        assert_eq!(first.control()[0], 1.);
        assert_eq!(first.control()[2], 1.);
        for ignored in [
            None,
            Some(vec![]),
            Some(vec![0.]),
            Some(vec![0.; 3]),
            Some(vec![0.; 9]),
        ] {
            assert_eq!(set(ignored), 1);
            assert_eq!(jet(), Some(first));
        }
        assert_eq!(set(Some(vec![0.; 10])), 0);
        assert_eq!(jet(), Some(first));
        assert_eq!(
            reader::set_visual_override(guid, 0x10009, Some(Some(vec![0., 0.]))),
            1
        );
        assert_eq!(jet().unwrap().control()[2], 51.);
        assert_eq!(set(Some(vec![0.25, 1.])), 1);
        assert_eq!(jet().unwrap().control()[0], 51.);
        assert_eq!(reader::object_remove_visual_override(guid, 0), 1);
        assert!(jet().is_some());
        assert_eq!(reader::object_remove_visual_override(guid, 9), 1);
        assert_eq!(jet(), None);
        assert_eq!(super::particle_jet(guid).enabled, 0);
        assert_eq!(set(Some(vec![0.25, 1.])), 1);
        assert_eq!(jet().unwrap().control()[0], 1.);
        assert_eq!(reader::set_visual_override(guid, 0, Some(None)), 1);
        assert_eq!(jet(), None);
        assert!(READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .is_empty());
        Ok(())
    }

    #[test]
    fn visual_none_finishes_impact_and_preserves_unrelated_materials() -> Result<()> {
        use oh_world::native_objects::appearance::{ALIEN_FIXUP, METEOR_SHADOW, WEREWOLF_FIXUP};

        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        let guid = reserve(false)?.guid;
        let draw = || {
            let readers = READERS.lock().unwrap();
            let draw = readers
                .active
                .as_ref()
                .unwrap()
                .world
                .model_draw_state(guid)
                .unwrap();
            (
                draw.visual_overrides.clone(),
                draw.tan_fixup_female,
                draw.disabled_fixups.clone(),
            )
        };
        let set = |kind, values| reader::set_visual_override(guid, kind, Some(values));
        assert_eq!(set(1, Some(vec![2.; 6])), 1);
        assert_eq!(set(6, None), 1);
        assert_eq!(set(10, Some(vec![0.5; 9])), 1);
        assert_eq!(set(8, None), 1);
        assert!(READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .world
            .set_visual_fixup(guid, 0x1234, vec![7.], false));
        assert_eq!(draw().0.len(), 5);
        assert_eq!(reader::object_remove_visual_override(guid, 0), 1);
        assert!(draw().0.contains_key(&METEOR_SHADOW));
        assert_eq!(set(0, Some(vec![0.; 10])), 0);
        assert!(draw().1);
        assert_eq!(set(0, Some(Vec::new())), 1);
        let reset = draw();
        assert_eq!(reset.0.len(), 1);
        assert_eq!(reset.0[&0x1234], vec![7.]);
        assert!(!reset.1);
        assert_eq!(
            reset.2.iter().copied().collect::<Vec<_>>(),
            vec![ALIEN_FIXUP]
        );
        assert_eq!(set(0, None), 1);
        assert_eq!(draw(), reset);
        assert_eq!(set(6, None), 1);
        assert!(draw().0.contains_key(&ALIEN_FIXUP));
        assert!(draw().2.is_empty());

        for kind in 2..=5 {
            assert_eq!(set(kind, Some(vec![42.])), 1);
        }
        assert_eq!(reader::object_remove_visual_override(guid, 5), 1);
        assert!(draw().0.contains_key(&WEREWOLF_FIXUP));
        assert_eq!(set(0, None), 1);
        assert_eq!(draw().2.len(), 5);
        for kind in [2, 3, 4, 6] {
            assert_eq!(reader::object_remove_visual_override(guid, kind), 1);
        }
        assert_eq!(
            draw().2.into_iter().collect::<Vec<_>>(),
            vec![WEREWOLF_FIXUP]
        );
        assert!(READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .is_empty());
        Ok(())
    }

    /// Spawners and jigs carry a model for the people who built the world.
    #[test]
    fn a_debug_model_is_drawn_neither_from_the_catalog_nor_from_the_save() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        for (model_flags, shown) in [(0, true), (1 << 30, true), (1 << 31, false)] {
            let object = reserve_kind(false, model_flags)?;
            let guid = object.guid;
            let position = [11., 0., 13.];
            assert_eq!(
                reader::add_object_to_managers(guid, 71, position, [1., 0., 0.]),
                1
            );
            let place = reader::SavedPlacedLocation {
                lot: 29,
                level: 3,
                room: Some(7),
            };
            (READERS.lock().unwrap().active.as_mut().unwrap())
                .locations
                .insert(guid, place);
            assert!(reader::publish_object(object));
            pump();
            let drawn = frame(29).unwrap().iter().any(|n| n.model.guid == guid);
            assert_eq!(drawn, shown, "{model_flags:#x}");
            let suppressed = suppressed_models(&[guid]).unwrap();
            assert_eq!(suppressed.is_empty(), shown, "{model_flags:#x}");
        }
        Ok(())
    }

    /// The lot keeps its saved placements, so it has to hear that scripts have
    /// destroyed one: the jigs of a finished talk, a plate that was cleared.
    #[test]
    fn a_saved_model_leaves_the_view_with_its_object() -> Result<()> {
        use oh_world::native_objects::NativeObjectState;
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let guid = (1 << 51) + 9;
        let mut world = NativeObjects::from_saved([NativeObjectState {
            guid,
            group: 1,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: Default::default(),
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: None,
            location: None,
        }])?;
        world.restore_appearance(guid, Appearance::from_saved(Some(0), Some((0, u32::MAX))));
        let mounted = reader::SavedNativeReader::mount(
            world,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        assert!(reader::begin_initialization(mounted.handle()));
        assert!(suppressed_models(&[guid]).unwrap().is_empty());
        assert!(reader::destroy_saved(guid)?.is_some());
        assert_eq!(suppressed_models(&[guid]).unwrap(), [guid]);
        Ok(())
    }

    #[test]
    fn entry_delivers_one_live_node_until_exit_or_destruction() -> Result<()> {
        let _lock = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            71,
            vec![],
            Default::default(),
            None,
        )?;
        let object = reserve(false)?;
        let guid = object.guid;
        let position = [11., 0., 13.];
        assert_eq!(
            reader::add_object_to_managers(guid, 71, position, [1., 0., 0.]),
            1
        );
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.locations.insert(
                guid,
                reader::SavedPlacedLocation {
                    lot: 29,
                    level: 3,
                    room: Some(7),
                },
            );
            assert!(reader.world.set_dynamic_location_flags(object.handle, 1));
        }
        assert!(frame(29).unwrap().is_empty());
        pump();
        assert!(frame(29).unwrap().is_empty());
        assert!(reader::publish_object(object));
        let before = frame(29).unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].model.world[3], position);
        assert_eq!(before[0].model.allow_hiding, 1);
        assert_eq!(before[0].model.instance, 5);
        assert_eq!(before[0].model.guid, guid);
        assert!(frame(30).unwrap().is_empty());
        reader::add_object_to_scene(guid);
        reader::add_object_to_scene(guid);
        reader::add_object_to_scene(0);
        pump();
        assert_eq!(before, frame(29).unwrap());
        assert_eq!(reader::object_manager_id(guid), 71);
        reader::remove_object_from_manager(guid);
        pump();
        assert!(frame(29).unwrap().is_empty());
        reader::add_object_to_scene(guid);
        assert_eq!(reader::object_manager_id(guid), 0);
        assert!(frame(29).unwrap().is_empty());
        pump();
        assert_eq!(before, frame(29).unwrap());
        reader::set_object_hidden(guid, 2);
        pump();
        assert_eq!(before, frame(29).unwrap());
        reader::set_object_hidden(guid, 4);
        pump();
        assert!(frame(29).unwrap().is_empty());
        reader::set_object_hidden(guid, 0);
        pump();
        use std::sync::atomic::{AtomicBool, Ordering};
        static VISITED_UNLOCKED: AtomicBool = AtomicBool::new(false);
        extern "system" fn collect(_: *mut std::ffi::c_void, _: *const CreatedModelV1) {
            VISITED_UNLOCKED.store(READERS.try_lock().is_ok(), Ordering::Relaxed);
        }
        assert_eq!(
            oh_saved_visit_model_frame_v1(29, Some(collect), std::ptr::null_mut()),
            1
        );
        assert!(VISITED_UNLOCKED.load(Ordering::Relaxed));
        assert_eq!(
            oh_saved_visit_model_frame_v1(29, None, std::ptr::null_mut()),
            -1
        );
        // An object in a slot names its owner, which can take it out of sight.
        assert_eq!(before[0].parent, 0);
        let product = Tgi {
            type_id: types::OBJD,
            group: 3,
            instance: 6,
        };
        let look = Appearance::from_catalog(true, true);
        let shelf = reader::stage_object(product, None, Some(None), None, true, look)?;
        assert!(reader::publish_object(shelf));
        let shelf = shelf.guid;
        assert_eq!(
            reader::add_object_to_managers(shelf, 71, position, [0., 0., 1.]),
            1
        );
        let status = {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.locations.insert(
                shelf,
                reader::SavedPlacedLocation {
                    lot: 29,
                    level: 3,
                    room: Some(7),
                },
            );
            let slot = oh_world::native_objects::NativeParent {
                guid: shelf,
                slot_hash: 1,
                flags: [0; 2],
            };
            let frame = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
            reader.world.attach_to_slot(guid, slot, frame, false)
        };
        assert!(matches!(
            status,
            Some(oh_world::native_objects::SlotAttachment::Attached)
        ));
        let attached = frame(29).unwrap();
        let cup = attached.iter().find(|node| node.model.guid == guid);
        assert_eq!(cup.map(|node| node.parent), Some(shelf));
        reader::add_object_to_scene(guid);
        assert_eq!(reader::destroy_dynamic(guid), Some(true));
        let cancelled = reserve(true)?;
        reader::add_object_to_scene(cancelled.guid);
        reader::rollback_object(cancelled);
        pump();
        assert!(frame(29).unwrap().is_empty());
        let unsupported = reserve(true)?;
        assert!(reader::publish_object(unsupported));
        reader::add_object_to_scene(unsupported.guid);
        pump();
        pump();
        {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            assert!(
                reader
                    .world
                    .model_draw_state(unsupported.guid)
                    .unwrap()
                    .in_default_scene
            );
            assert_eq!(
                reader.unimplemented.get("World_AddObjectToSceneImpl"),
                Some(&1)
            );
            assert!(!reader
                .unimplemented
                .contains_key("World_AddObjectToObjectManagersImpl"));
        }
        assert_eq!(reader::destroy_dynamic(unsupported.guid), Some(true));
        Ok(())
    }
}
