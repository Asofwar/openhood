//! Save information handles retain the name independently of a load or menu request.

use std::{
    collections::HashMap,
    io::{self, Write},
    path::Path,
    sync::{Mutex, PoisonError},
};

use anyhow::{anyhow, bail, ensure, Context, Result};

pub(crate) mod new_game;
#[allow(unsafe_code)]
mod write;
use oh_dbpf::Tgi;
use oh_formats::{lot, save_objects, types};
use oh_world::native_objects::{
    NativeGroupFrame, NativeObjectState, NativeObjects, NativeParent, NativeTransform,
};
#[cfg(test)]
pub(crate) use write::{encode_world, is_own_world};
pub(crate) use write::{save_game, save_world};

use crate::{
    resources,
    roof_volumes::outline::{RoofPlan, Roofs},
    route_search::height::foundation::{deck_bytes, fountain_at, Deck},
    save_resource_scope,
    save_slot::IndexedSaveSlot,
    save_stream::SaveStream,
    save_stream_bridge,
    saved_lot_groups::{self, SavedLotBinding},
    saved_native_payloads,
    saved_native_reader::{clear_lot_place, SavedNativeReader, SavedPlacedLocation},
    saved_world_objects::{
        self, deferred_scripts, refreshed_animation, resource_substitutions, SavedWorldObject,
        SavedWorldObjects,
    },
    saved_world_routing::SavedWorldRouting,
    scene_ray::{roofs::Roof as RoofPiece, WallBox},
    world_load::index_lots,
};

pub(crate) fn configured_slot_matches(name: &std::ffi::OsStr) -> bool {
    std::env::var_os("OPENHOOD_BOOT_SAVE").is_some_and(|path| !path.is_empty() && path == name)
}

type Name = std::sync::Arc<std::ffi::OsString>;
struct SaveHandles {
    names: crate::host_handles::Table<Name>,
    current: Option<Name>,
    guid: u64,
    generation: u64,
}
static SAVES: Mutex<SaveHandles> = Mutex::new(SaveHandles {
    names: crate::host_handles::Table::new(),
    current: None,
    guid: 0,
    generation: 0,
});

/// A script may query the selected name during deserialization, release its
/// own handle, or explicitly reset the location. Roll back a failed load only
/// while it is still the owner of the current selection.
struct Selection {
    previous: Option<Name>,
    previous_guid: u64,
    generation: u64,
    prepared: bool,
}

impl Selection {
    fn enter(name: Name, guid: Option<u64>) -> Self {
        let mut saves = SAVES.lock().unwrap_or_else(PoisonError::into_inner);
        saves.generation = saves.generation.wrapping_add(1);
        let previous_guid = saves.guid;
        if let Some(value) = guid {
            saves.guid = value;
        }
        Self {
            previous: saves.current.replace(name),
            previous_guid,
            generation: saves.generation,
            prepared: false,
        }
    }
}
impl Drop for Selection {
    fn drop(&mut self) {
        if !self.prepared {
            let mut saves = SAVES.lock().unwrap_or_else(PoisonError::into_inner);
            if saves.generation == self.generation {
                saves.current = self.previous.take();
                saves.guid = self.previous_guid;
            }
        }
    }
}

pub(crate) fn game_guid() -> u64 {
    SAVES.lock().unwrap_or_else(PoisonError::into_inner).guid
}

pub(crate) fn reset_location() {
    let guid = crate::download_content::generate_guid();
    let mut prepared = PREPARED_SAVE.lock().unwrap_or_else(PoisonError::into_inner);
    {
        let mut saves = SAVES.lock().unwrap_or_else(PoisonError::into_inner);
        saves.current = None;
        saves.guid = guid;
        saves.generation = saves.generation.wrapping_add(1);
    }
    let result = crate::save_changes::reset_current(guid);
    if let (Some(world), Ok(Some((current, previous)))) = (prepared.as_mut(), &result) {
        // The active NHD may still be mounted from a travel revision. Keep
        // its input directory available to Save As after clearing the name.
        if &world.source == current {
            world.source = previous.clone();
        }
    }
    drop(prepared);
    if let Err(e) = result {
        crate::saved_native_reader::record_unimplemented("LoadSaveManager_ResetSaveLocation_Impl");
        eprintln!("Cannot reset current save location: {e:#}");
    }
}

pub(crate) fn household_lot() -> u64 {
    PREPARED_SAVE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or(0, |world| world.household_lot)
}

struct PreparedSave {
    source: std::path::PathBuf,
    household_lot: u64,
    managed: ManagedSaveLease,
    reader: SavedNativeReader,
    objn_substitutions: Option<u32>,
    /// Set for a game that started in an installed world.
    first_save: Option<new_game::FirstSave>,
    _resources: save_resource_scope::SavedWorldMount,
}

pub(crate) struct StagedNativeWorld {
    pub(crate) reader: SavedNativeReader,
    objn_substitutions: Option<u32>,
    deferred_catalog_changes: Option<i32>,
    new_scripts: Vec<new_game::NewScript>,
}

struct ManagedSaveLease(u32);

impl ManagedSaveLease {
    fn release(&mut self, release_objects: impl FnOnce(u32) -> bool) -> bool {
        if self.0 != 0 && !release_objects(self.0) {
            return false;
        }
        self.0 = 0;
        true
    }
}

impl Drop for ManagedSaveLease {
    fn drop(&mut self) {
        if !self.release(save_stream_bridge::release_objects) {
            let _ = writeln!(
                io::stderr().lock(),
                "Could not release the managed saved world."
            );
        }
    }
}

static PREPARED_SAVE: Mutex<Option<PreparedSave>> = Mutex::new(None);

pub(super) fn prepared_objn_substitutions(handle: u32) -> Option<u32> {
    let prepared = PREPARED_SAVE.lock().ok()?;
    let world = prepared
        .as_ref()
        .filter(|world| world.reader.handle() == handle)?;
    world.objn_substitutions
}

pub(super) fn unload_prepared_world(handle: u32) -> bool {
    let mut world = {
        let mut prepared = PREPARED_SAVE.lock().unwrap_or_else(PoisonError::into_inner);
        if !prepared
            .as_ref()
            .is_some_and(|world| world.reader.handle() == handle)
        {
            return false;
        }
        prepared.take().expect("checked prepared reader")
    };
    if !world.managed.release(save_stream_bridge::release_objects) {
        // The reader and resource leases still exclude another load during managed release.
        *PREPARED_SAVE.lock().unwrap_or_else(PoisonError::into_inner) = Some(world);
        return false;
    }
    drop(world);
    true
}

pub(crate) fn create(id: Option<&std::ffi::OsStr>) -> u32 {
    let Some(id) = id.filter(|text| !text.is_empty()) else {
        return 0;
    };
    SAVES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .names
        .insert(std::sync::Arc::new(id.to_owned()))
}

pub(crate) fn release(id: u32) -> i8 {
    SAVES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .names
        .remove(&id);
    1
}

pub(crate) fn identifier(id: u32) -> *mut std::ffi::c_void {
    use std::os::windows::ffi::OsStrExt;
    let Some(name) = SAVES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .names
        .get(&id)
        .cloned()
    else {
        return std::ptr::null_mut();
    };
    let units = name.encode_wide().collect::<Vec<_>>();
    resources::task_string(&units, 0u16).map_or(std::ptr::null_mut(), |p| p.cast())
}

pub(crate) fn current() -> u32 {
    let mut saves = SAVES.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(active) = saves.current.clone() else {
        return 0;
    };
    saves.names.insert(active)
}

fn index(name: &std::ffi::OsStr) -> Result<IndexedSaveSlot> {
    let path = crate::save_changes::resolve(name).context("unknown save name")?;
    let slot = IndexedSaveSlot::open(Path::new(&path)).context("open selected save slot")?;
    let lots = index_lots(slot.active_world()).context("index saved lots")?;
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tIndexed local save ({} world containers, {} DBPF containers, {} entries; selected world: {} lot locations, {} lot descriptions)",
        slot.world_count(),
        slot.package_count(),
        slot.entry_count(),
        lots.lot_locations,
        lots.lot_descriptions
    );
    Ok(slot)
}

pub(crate) fn load(id: u32) -> i8 {
    if let Err(error) = read_saved_objects(id) {
        let _ = writeln!(
            io::stderr().lock(),
            "Could not restore the selected save: {error:#}"
        );
    }
    // A prepared world still needs the native save completion and scene-ready phases.
    0
}

fn read_saved_objects(id: u32) -> Result<()> {
    ensure!(
        PREPARED_SAVE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none(),
        "unload the already prepared save before opening another world"
    );
    let name = SAVES
        .lock()
        .map_err(|_| anyhow!("save lock was poisoned"))?
        .names
        .get(&id)
        .cloned()
        .context("invalid save handle")?;
    let indexed = index(&name)?;
    let source = crate::save_changes::resolve(&name).context("selected slot was removed")?;
    crate::save_changes::keep_opened(&source);
    let slot = &indexed;
    let household = slot
        .active_household()
        .context("read active household metadata")?;
    let lot_key = slot.start_lot(household)?;
    let package = slot.active_world_package();
    let objects = slot.active_world_objects()?;
    let graph = save_objects::parse(&objects).context("index saved script objects")?;
    // The town editor saves a game that no household is played in.
    let saved_household = (household.household_id != 0)
        .then(|| save_objects::household::read_active_household(&graph, household))
        .transpose()
        .context("match active household in saved script objects")?;
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tMatched active household in saved script object graph ({} records, {} classes, {} resource keys, {} members)",
        graph.record_count(),
        graph.class_count(),
        graph.resource_key_count(),
        saved_household.as_ref().map_or(0, |saved| saved.member_ids.len()),
    );
    let staged = saved_world_objects::parse(&package, &graph)
        .and_then(|saved| stage_native_world(saved, slot, &graph))
        .context("stage saved native objects")?;
    let stream = SaveStream::open(objects.into_owned())
        .map_err(|status| anyhow!("could not open the saved object stream ({status})"))?;
    let world_identity = match crate::world_name::for_save(slot) {
        Ok(identity) => Some(identity),
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot identify the active save world: {error:#}"
            );
            None
        }
    };
    let sky_times = match crate::sky_time::for_save(slot) {
        Ok(times) => Some(times),
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot read the active world's daylight times: {error:#}"
            );
            None
        }
    };
    let mount = save_resource_scope::mount_saved_world(package, world_identity, sky_times)?;
    if let Some(travel) = slot.travel_database() {
        mount.add_travel_photos(travel)?;
    }
    match slot.installed_base_package() {
        Ok(base) => mount.set_base_pictures(base),
        Err(error) => eprintln!("Cannot read the pictures of the installed world: {error:#}"),
    }
    save_resource_scope::set_file_name(slot.active_world_file_name());
    match crate::world_load::metadata::for_save(slot) {
        Ok(key) => save_resource_scope::set_world_name_key(key),
        Err(error) => eprintln!("Cannot read the active world's localization key: {error:#}"),
    }
    if let (Some(db), Some(name)) = (
        save_resource_scope::companions(),
        slot.active_world_file_name(),
    ) {
        db.write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .mount(&name, slot.companion_packages());
    }
    let (handle, world) = (staged.reader.handle(), slot.active_world());
    let base = slot.installed_base().ok();
    crate::saved_native_reader::camera::flight::load(handle, world, base);
    crate::saved_native_reader::world_weather::load_profiles(handle, world, base);
    crate::saved_native_reader::lot_state::tuning::load(handle, world, base);
    if let Err(error) = staged
        .reader
        .initialize_grid(slot.active_world(), world_identity)
    {
        let _ = writeln!(
            io::stderr().lock(),
            "Saved water routing unavailable: {error:#}"
        );
    }
    // In a save of the original the saved shapes hold until their objects
    // register again, even where they do not fit.
    let start = std::time::Instant::now();
    let built = if write::is_own_world(slot.active_world()) {
        staged.reader.register_outdated_shapes().map(Some)
    } else {
        Ok(None)
    };
    match built {
        Ok(None) => staged.reader.shape_decks(),
        Ok(Some(rebuilt)) => {
            let refused = &rebuilt.refused;
            let _ = writeln!(
                io::stderr().lock(),
                "Checked the saved routing shapes in {:.0?}: {} did not fit, {} refused {:016X?}",
                start.elapsed(),
                rebuilt.owners.len(),
                refused.len(),
                &refused[..refused.len().min(8)]
            );
            let start = std::time::Instant::now();
            let edited = staged.reader.rebuild_edited_lots(&rebuilt.owners);
            let _ = match edited {
                Ok(edited) => writeln!(
                    io::stderr().lock(),
                    "Checked the saved lot passages in {:.0?}: took out those of {} owners, made those of {} doors, rebuilt {:016X?}, refused {:016X?}, new shapes in {:016X?}",
                    start.elapsed(),
                    edited.removed.len(),
                    edited.doors.len(),
                    edited.rebuilt,
                    edited.refused,
                    edited.built
                ),
                Err(error) => writeln!(
                    io::stderr().lock(),
                    "Saved lot passages were not checked: {error:#}"
                ),
            };
        }
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Saved routing shapes were not checked: {error:#}"
            );
        }
    }
    {
        resources::read_saved_lot(lot_key).context("read active lot from the mounted save")?;
        let mut selection = Selection::enter(name, slot.game_guid()?);
        // Neither the slot registry nor a world lock is held across managed reentry.
        let status = save_stream_bridge::read_objects(
            &stream,
            Some(&staged.reader),
            household,
            saved_household.as_ref(),
            staged.deferred_catalog_changes,
            &staged.new_scripts,
        )?;
        let StagedNativeWorld {
            reader,
            objn_substitutions,
            ..
        } = staged;
        let managed = (status == save_stream_bridge::WORLD_PREPARED)
            .then(|| ManagedSaveLease(reader.handle()));
        let verification = verify_managed_load(&reader, status);
        if let Some(managed) = managed {
            let handle = reader.handle();
            *PREPARED_SAVE.lock().unwrap_or_else(PoisonError::into_inner) = Some(PreparedSave {
                source,
                household_lot: lot_key.instance,
                managed,
                reader,
                objn_substitutions: objn_substitutions.filter(|_| verification.is_ok()),
                first_save: None,
                _resources: mount,
            });
            if let Err(error) = verification {
                if !unload_prepared_world(handle) {
                    return Err(error.context(
                        "validation failed and the prepared owner is still awaiting unload",
                    ));
                }
                return Err(error);
            }
            selection.prepared = true;
            let _ = writeln!(
                io::stdout().lock(),
                "BOOT_STAGE\tPrepared saved world retained for deferred save completion and scene readiness"
            );
            if let Some(count) = prepared_objn_substitutions(handle) {
                let _ = writeln!(
                    io::stdout().lock(),
                    "BOOT_STAGE\tVerified modern OBJN contribution to save completion ({count})"
                );
            }
            return Ok(());
        }
        verification?;
        anyhow::bail!("scoped saved-object probe did not activate the world")
    }
}

fn verify_managed_load(reader: &SavedNativeReader, status: i32) -> Result<()> {
    let resolved = reader.resolved_counts()?;
    if !resolved.is_empty() {
        let rendered = resolved
            .iter()
            .map(|(type_id, count)| format!("{type_id:08X}={count}"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            io::stdout().lock(),
            "BOOT_STAGE\tRestored scoped native handles ({rendered})"
        );
    }
    let unresolved = reader.unresolved()?;
    ensure!(
        unresolved.is_empty(),
        "unresolved native payload references during managed load ({} missing, unrestored by type: {})",
        unresolved.missing,
        unresolved
            .unrestored
            .iter()
            .map(|(type_id, count)| format!("{type_id:08X}={count}"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    let unsupported = reader.unsupported_calls()?;
    ensure!(
        unsupported.is_empty() || save_stream_bridge::scouting(),
        "managed save load requested unsupported native operations ({})",
        unsupported
            .iter()
            .map(|(entry_point, count)| format!("{entry_point}={count}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    ensure!(
        status == 2 || status == save_stream_bridge::WORLD_PREPARED,
        "managed object post-load did not finish"
    );
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tCompleted saved object post-load with {} staged entities and {} script proxies",
        reader.object_count(), reader.bindings().len()
    );
    Ok(())
}

/// Parent, slot or bone hash, whether it names a bone, and the frame.
type StaticSlotMatrix = ((u64, u32, bool), [[f32; 4]; 3]);

/// The static frames of the saved links. `resting_bone` gives the rest pose of
/// a rig bone, for a bone that no slot of its owner follows.
/// The height of the sea in the frame of every object that stands by itself.
fn sea_from(objects: &[NativeObjectState], sea: Option<f32>) -> HashMap<u64, f32> {
    let Some(sea) = sea else {
        return HashMap::new();
    };
    objects
        .iter()
        .filter_map(|object| Some((object.guid, sea - object.world_transform()?.position[1])))
        .collect()
}

/// `water` has the height of the sea in the frame of each parent.
fn saved_static_slots(
    objects: &[SavedWorldObject],
    water: &HashMap<u64, f32>,
    mut load: impl FnMut(Tgi) -> Option<lot::SlotTable>,
    mut resting_bone: impl FnMut(Tgi, u32) -> Option<[[f32; 4]; 3]>,
) -> Vec<StaticSlotMatrix> {
    let slot_resources: HashMap<u64, Tgi> = objects
        .iter()
        .filter_map(|object| {
            let key = object.slots?;
            (key.type_id == lot::RSLT_TYPE).then_some((object.guid, key))
        })
        .collect();
    let attached: std::collections::BTreeSet<_> = objects
        .iter()
        .filter_map(|object| object.transform.as_ref()?.parent.as_ref())
        // Slots named by hash bind whatever the holder byte says; the second
        // byte asks for a rig bone instead.
        .map(|parent| (parent.object_id, parent.slot_hash, parent.flags[1] != 0))
        .collect();
    let rigs: HashMap<u64, Tgi> = objects
        .iter()
        .filter_map(|object| Some((object.guid, object.animation_rig?)))
        .collect();
    let mut by_resource = HashMap::<Tgi, Option<lot::SlotTable>>::new();
    attached
        .into_iter()
        .filter_map(|link @ (parent, name, bone)| {
            let rows = slot_resources.get(&parent).and_then(|&key| {
                let rows = by_resource.entry(key).or_insert_with(|| load(key));
                rows.as_ref()
            });
            let matrix = if bone {
                rows.and_then(|rows| Some(rows.bone_slot(name)?.matrix))
                    .or_else(|| resting_bone(*rigs.get(&parent)?, name))
            } else {
                let rows = rows?;
                rows.static_placement_matrix(name).or_else(|| {
                    let mut rows = rows.clone();
                    rows.float(*water.get(&parent)?);
                    rows.static_placement_matrix(name)
                })
            };
            matrix.map(|matrix| (link, matrix))
        })
        .collect()
}

fn slot_table(key: Tgi) -> Option<lot::SlotTable> {
    crate::slots::read_slot_resource(key, |bytes| Ok(lot::parse_slot_table(bytes)?)).ok()
}

/// Frees every object that was saved in a slot its parent does not have. TS3W
/// passes over such a link, so the object hangs on nothing and its local pose is
/// that in the world.
fn free_lost_children(
    objects: &mut [NativeObjectState],
    mut load: impl FnMut(Tgi) -> Option<lot::SlotTable>,
) {
    let tables: HashMap<u64, Tgi> = objects
        .iter()
        .filter_map(|object| Some((object.guid, object.slot_resource?)))
        .filter(|(_, key)| key.type_id == lot::RSLT_TYPE)
        .collect();
    let mut read = HashMap::new();
    for object in objects {
        let Some(transform) = object.transform.as_mut() else {
            continue;
        };
        // A link to a rig bone goes by other rules.
        let Some(parent) = transform.parent.filter(|parent| parent.flags[1] == 0) else {
            continue;
        };
        let Some(&key) = tables.get(&parent.guid) else {
            continue;
        };
        let table = read.entry(key).or_insert_with(|| load(key));
        // An unread table tells nothing about its slots.
        if matches!(table, Some(table) if !table.contains_name(parent.slot_hash)) {
            transform.parent = None;
        }
    }
}

fn saved_resting_bone(rig: Tgi, bone: u32) -> Option<[[f32; 4]; 3]> {
    let bytes = crate::object_factory::saved_or_catalog(rig).ok()??;
    let rig = oh_formats::rig::parse(&bytes).ok()?;
    oh_world::native_objects::attachment::resting_bone_frame(&rig, bone)
}

#[derive(Clone, Copy)]
struct SavedLotFootprint {
    frame: NativeGroupFrame,
    dimensions: [u32; 2],
    level_range: [i32; 2],
}

impl SavedLotFootprint {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let desc = lot::parse_description(bytes)?;
        Ok(Self {
            frame: NativeGroupFrame {
                origin: desc.origin,
                heading: desc.heading,
            },
            dimensions: desc.dimensions,
            level_range: desc.level_range,
        })
    }

    fn local_position(self, position: [f32; 3]) -> [f32; 2] {
        let x = position[0] - self.frame.origin[0];
        let z = position[2] - self.frame.origin[2];
        let (sin, cos) = self.frame.heading.sin_cos();
        [cos * x - sin * z, sin * x + cos * z]
    }

    /// Whether the lot's own frame holds the world point: local X and Z lie
    /// in `[0, width] x [0, depth]`, borders included.
    fn holds(self, position: [f32; 3]) -> bool {
        let [x, z] = self.local_position(position);
        let [width, depth] = self.dimensions;
        (0.0..=width as f32).contains(&x) && (0.0..=depth as f32).contains(&z)
    }

    /// The room at a point of the lot; `None` without a readable grid. What
    /// the grid does not hold, such as the far edges of the lot, is room 0.
    fn room(self, bytes: &[u8], local: [f32; 2], level: i32) -> Option<i16> {
        let [low, high] = self.level_range;
        let levels = u32::try_from(high.checked_sub(low)?.checked_add(1)?).ok()?;
        let layer = u32::try_from(level.checked_sub(low)?).ok();
        let grid = lot::rooms::parse(bytes).ok()?;
        let [width, depth] = self.dimensions;
        if grid.dimensions() != [width, depth, levels] {
            return None;
        }
        Some(layer.and_then(|layer| grid.room(local, layer)).unwrap_or(0))
    }
}

/// Whether the lot's roof resource lists any roof piece.
pub(super) fn lot_has_roof_pieces(package: &oh_dbpf::Package, lot_id: u64) -> Result<bool> {
    let key = Tgi {
        type_id: types::LOT_ROOF,
        group: 0,
        instance: lot_id,
    };
    Ok(!lot::parse_roof(&read_lot_resource(package, key)?)?
        .pieces
        .is_empty())
}

fn read_lot_resource(package: &oh_dbpf::Package, key: Tgi) -> Result<std::borrow::Cow<'_, [u8]>> {
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == key)
        .with_context(|| format!("missing saved lot resource {key}"))?;
    Ok(package.read(entry)?)
}

/// The rooms of a lot in one definition. A lot of an earlier version has no
/// platform rooms; the engine makes that grid, with room 0 everywhere.
pub(super) fn room_grid(
    package: &oh_dbpf::Package,
    lot_id: u64,
    definition: i32,
    dimensions: [u32; 3],
) -> Result<std::borrow::Cow<'_, [u8]>> {
    use lot::rooms;

    let key = rooms::definition_key(lot_id, definition);
    // A grid that is there and cannot be read stays an error.
    if let Some(saved) = package.stream(key)? {
        return Ok(saved);
    }
    let lists = (definition == rooms::PLATFORM)
        .then(|| {
            package
                .stream(rooms::classification_key(lot_id))
                .ok()
                .flatten()
        })
        .flatten();
    let made = lists.and_then(|bytes| rooms::platforms_of_old_lot(&bytes, dimensions));
    made.map(Into::into)
        .with_context(|| format!("missing saved lot resource {key}"))
}

fn saved_lot_point(
    package: &oh_dbpf::Package,
    lot_id: u64,
    position: [f32; 3],
    for_room: bool,
) -> Result<([f32; 2], [u32; 3], i32, i32)> {
    let read = |key| read_lot_resource(package, key);
    saved_lot_point_of(package, lot_id, position, for_room, read)
}

/// As [`saved_lot_point`] with the resources of the lot that `read` gives.
fn saved_lot_point_of<B: std::ops::Deref<Target = [u8]>>(
    package: &oh_dbpf::Package,
    lot_id: u64,
    position: [f32; 3],
    for_room: bool,
    read: impl Fn(Tgi) -> Result<B>,
) -> Result<([f32; 2], [u32; 3], i32, i32)> {
    use lot::floors;

    let bytes = read(Tgi {
        type_id: types::LDES,
        group: 0,
        instance: lot_id,
    })?;
    let desc = lot::parse_description(&bytes)?;
    let diving_lot = (desc.class, desc.subtype) == (1, Some(0x50));
    let submerged = for_room
        && desc.version >= 58
        && *desc
            .tail
            .get(9)
            .context("truncated LDES floor boundary flag")?
            != 0;
    let lot = SavedLotFootprint {
        frame: NativeGroupFrame {
            origin: desc.origin,
            heading: desc.heading,
        },
        dimensions: desc.dimensions,
        level_range: desc.level_range,
    };
    let [x, z] = lot.local_position(position);
    let y = position[1] - desc.origin[1];
    let [width, depth] = desc.dimensions;
    let [lowest, highest] = desc.level_range;
    let levels = u32::try_from(i64::from(highest) - i64::from(lowest) + 1)?;
    let bytes = read(floors::height_grid_key(lot_id))?;
    let heights = floors::HeightGrid::parse(&bytes)?;
    let terrain_bytes = read(floors::terrain_grid_key(lot_id))?;
    let terrain = floors::TerrainGrid::parse(&terrain_bytes)?;
    let vertices = [
        width.checked_add(1).context("lot width")?,
        depth.checked_add(1).context("lot depth")?,
    ];
    ensure!(
        heights.dimensions() == [vertices[0], vertices[1], levels]
            && terrain.dimensions() == vertices,
        "lot elevation grids do not match LDES"
    );
    let ground = if diving_lot {
        None
    } else {
        Some(
            terrain
                .height([x, z])
                .context("missing terrain height at position")?,
        )
    };
    let level = if for_room && (diving_lot || submerged) {
        // Open water raises the mark between level 0 and the level above it,
        // except in a pool of a lot whose ground is under water.
        let view = crate::route_search::world_lot::LotView::read(package, lot_id)
            .context("missing lot description")?;
        view.nearest_level(view.local(position), false).ok()
    } else if for_room {
        heights.nearest_level([x, y, z], lowest, ground)
    } else {
        heights.level_at([x, y, z], lowest, ground)
    }
    .context("no geometric level at position")?;
    Ok(([x, z], [width, depth, levels], lowest, level))
}

/// The fifth of the six lot wall graphs (group `0x2E7B1E`), the one
/// `World_WallExistsBetweenImpl` searches.
pub(super) const WALL_QUERY_GRAPH_GROUP: u32 = 0x002e_7b1e;
/// The sixth lot wall graph, the walls of decks and foundations.
pub(super) const PLATFORM_WALL_GRAPH_GROUP: u32 = 0x002e_7b01;
/// A wall graph edge: each end's lot-local tile corner and level.
pub(super) type WallGraphEdge = [([f32; 2], i32); 2];

/// `World_WallExistsBetweenImpl` tests whether a wall of the saved lot
/// separates the centres of two tiles. Only walls whose first vertex lies on the
/// first tile's level count.
pub(super) fn wall_between_tiles(
    package: &oh_dbpf::Package,
    lot_id: u64,
    from: ([i32; 2], i32),
    to: ([i32; 2], i32),
) -> Result<bool> {
    let bytes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LOT_WALL,
            group: WALL_QUERY_GRAPH_GROUP,
            instance: lot_id,
        },
    )?;
    let graph = lot::parse_walls(&bytes)?;
    let centre = |([x, z], _): ([i32; 2], i32)| [x as f32 + 0.5, z as f32 + 0.5];
    let (a, b) = (centre(from), centre(to));
    Ok(graph.edges.iter().any(|edge| {
        let [first, second] = edge.vertices.map(|id| &graph.vertices[&id]);
        first.floor == from.1 && segment_crosses_wall([a, b], [first.position, second.position])
    }))
}

/// A crossing requires overlapping boxes and wall ends on opposite sides of
/// (or on) the query line. Query ends must lie strictly on opposite sides of the wall.
pub(super) fn segment_crosses_wall(query: [[f32; 2]; 2], wall: [[f32; 2]; 2]) -> bool {
    let [p, q] = query;
    let [a, b] = wall;
    for axis in 0..2 {
        let (low, high) = (p[axis].min(q[axis]), p[axis].max(q[axis]));
        if a[axis].min(b[axis]) > high || low > a[axis].max(b[axis]) {
            return false;
        }
    }
    let side = |origin: [f32; 2], direction: [f32; 2], point: [f32; 2]| {
        let cross = (point[1] - origin[1]) * direction[0] - (point[0] - origin[0]) * direction[1];
        if cross > 0.0 {
            1
        } else if cross < 0.0 {
            -1
        } else {
            0
        }
    };
    let line = [q[0] - p[0], q[1] - p[1]];
    let (ends_a, ends_b) = (side(p, line, a), side(p, line, b));
    if ends_a != 0 && ends_b != 0 && ends_a == ends_b {
        return false;
    }
    let along = [b[0] - a[0], b[1] - a[1]];
    let (from, to) = (side(a, along, p), side(a, along, q));
    from != 0 && to != 0 && from != to
}

#[test]
fn a_wall_separates_tile_centres_only_when_crossed() {
    let wall = [[2.0, 0.0], [2.0, 3.0]];
    assert!(segment_crosses_wall([[1.5, 1.5], [2.5, 1.5]], wall));
    assert!(segment_crosses_wall([[1.5, 1.5], [2.5, 3.5]], wall));
    assert!(!segment_crosses_wall([[1.5, 3.5], [2.5, 3.5]], wall));
    assert!(!segment_crosses_wall([[0.5, 1.5], [1.5, 1.5]], wall));
    // A query that ends on the wall line does not cross it.
    assert!(!segment_crosses_wall([[1.5, 1.5], [2.0, 1.5]], wall));
    // Touching a wall end with the query line still counts.
    assert!(segment_crosses_wall([[1.5, 2.0], [2.5, 4.0]], wall));
}

/// Lot-local X/Z and routing level of a world position on an ordinary saved
/// lot, as `RouteManager_AddPortal` derives a portal endpoint.
pub(super) fn portal_endpoint_on_lot(
    package: &oh_dbpf::Package,
    lot_id: u64,
    position: [f32; 3],
) -> Result<oh_formats::lot_routing::PortalEndpoint> {
    let ([x, z], _, _, level) = saved_lot_point(package, lot_id, position, false)?;
    Ok(oh_formats::lot_routing::PortalEndpoint { x, z, level })
}

pub(crate) mod streams;
use streams::LotStreams;
pub(super) mod terrain;
pub(super) use terrain::lot_surface;

/// The ponds dug on a saved lot, in file order; `None` when the lot has no
/// pond records.
pub(super) fn lot_ponds(
    package: &oh_dbpf::Package,
    lot_id: u64,
) -> Result<Option<Vec<lot::ponds::LotPond>>> {
    match read_lot_resource(package, lot::ponds::pond_records_key(lot_id)) {
        Ok(bytes) => Ok(Some(lot::ponds::parse_records(&bytes)?)),
        Err(_) => Ok(None),
    }
}

/// What the pond info of a lot pond reports, in world space.
pub(super) struct LotPondInfo {
    pub(super) position: [f32; 3],
    pub(super) frame: [[f32; 3]; 4],
    pub(super) best: [[f32; 3]; 4],
    pub(super) level: f32,
    pub(super) id: u32,
    pub(super) object: u64,
}

/// The pond info of the first lot pond whose id matches `id` as a signed
/// 16-bit value; `None` when the lot has no such pond.
pub(super) fn lot_pond_info(
    package: &oh_dbpf::Package,
    lot_id: u64,
    id: u32,
) -> Result<Option<LotPondInfo>> {
    let Some(ponds) = lot_ponds(package, lot_id)? else {
        return Ok(None);
    };
    let Some(pond) = ponds.iter().find(|pond| pond.id as i16 == id as i16) else {
        return Ok(None);
    };
    let ldes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let desc = lot::parse_description(&ldes)?;
    let (sin, cos) = desc.heading.sin_cos();
    let origin = desc.origin;
    // Corners from the far one round, the far edges pulled 0.9 m in and the
    // near edges pushed 0.1 m out, turned into the world like the lot.
    let corners = |[min_x, min_z, max_x, max_z]: [i32; 4]| {
        let [min_x, min_z, max_x, max_z] = [min_x, min_z, max_x, max_z].map(|value| value as f32);
        [
            [max_x - 0.9, max_z - 0.9],
            [max_x - 0.9, min_z - 0.1],
            [min_x - 0.1, min_z - 0.1],
            [min_x - 0.1, max_z - 0.9],
        ]
        .map(|[x, z]| {
            [
                x * cos + z * sin + origin[0],
                pond.water_level,
                z * cos - x * sin + origin[2],
            ]
        })
    };
    Ok(Some(LotPondInfo {
        position: pond.position,
        frame: corners(pond.frame),
        best: corners(pond.inner),
        level: pond.water_level,
        id: (pond.id as i32).max(0) as u32,
        object: pond.object,
    }))
}

/// The id of the lot pond at the lattice vertex nearest a world point on
/// level 0, or 0 where the vertex holds none, the point lies off the lot or
/// the lot has no pond grid.
pub(super) fn lot_pond_at(
    package: &oh_dbpf::Package,
    lot_id: u64,
    [x, z]: [f32; 2],
) -> Result<u32> {
    let ldes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let desc = lot::parse_description(&ldes)?;
    let footprint = SavedLotFootprint {
        frame: NativeGroupFrame {
            origin: desc.origin,
            heading: desc.heading,
        },
        dimensions: desc.dimensions,
        level_range: desc.level_range,
    };
    let local = footprint.local_position([x, 0., z]);
    let inside = local
        .iter()
        .zip(desc.dimensions)
        .all(|(&value, size)| (0. ..=size as f32).contains(&value));
    if !inside {
        return Ok(0);
    }
    let mut key = lot::ponds::pond_grid_key(lot_id);
    let bytes = match read_lot_resource(package, key) {
        Ok(bytes) => bytes,
        Err(_) => {
            key.group = lot::ponds::POND_GRID_FALLBACK_GROUP;
            match read_lot_resource(package, key) {
                Ok(bytes) => bytes,
                Err(_) => return Ok(0),
            }
        }
    };
    let grid = lot::ponds::BlockGrid::parse(&bytes)?;
    let vertex = local.map(|value| (value + 0.5).floor() as u32);
    // Grid values are signed; only positive ones name a pond.
    Ok(grid
        .value(vertex)
        .map(|value| value as i16)
        .filter(|&value| value > 0)
        .map_or(0, |value| value as u32))
}

/// World height of a saved lot's level-0 floor under a world point, the
/// ground the pond queries compare the water level with. The floor follows
/// the two triangles of each tile, split along its higher diagonal.
pub(super) fn lot_ground(package: &oh_dbpf::Package, lot_id: u64, xz: [f32; 2]) -> Result<f32> {
    let ldes = lot_description_bytes(package, lot_id)?;
    lot_ground_with(package, lot_id, &lot::parse_description(&ldes)?, xz)
}

fn lot_description_bytes(
    package: &oh_dbpf::Package,
    lot_id: u64,
) -> Result<std::borrow::Cow<'_, [u8]>> {
    read_lot_resource(package, lot_description_key(lot_id))
}

fn lot_description_key(lot_id: u64) -> Tgi {
    Tgi {
        type_id: types::LDES,
        group: 0,
        instance: lot_id,
    }
}

fn lot_ground_with(
    package: &impl LotStreams,
    lot_id: u64,
    desc: &lot::Description<'_>,
    [x, z]: [f32; 2],
) -> Result<f32> {
    use lot::floors;

    let [lowest, highest] = desc.level_range;
    ensure!(lowest <= 0 && 0 <= highest, "lot has no level 0");
    let footprint = SavedLotFootprint {
        frame: NativeGroupFrame {
            origin: desc.origin,
            heading: desc.heading,
        },
        dimensions: desc.dimensions,
        level_range: desc.level_range,
    };
    // The floor query nudges an outside point 0.01 inwards on each axis
    // and returns -100 if the point is still outside.
    const NUDGE: f32 = 0.01;
    let [width, depth] = desc.dimensions.map(|value| value as f32);
    let inward = |value: f32, size: f32| {
        let value = if value < 0.0 { value + NUDGE } else { value };
        if value > size {
            value - NUDGE
        } else {
            value
        }
    };
    let [local_x, local_z] = footprint.local_position([x, 0., z]);
    let local = [inward(local_x, width), inward(local_z, depth)];
    if !(0.0..=width).contains(&local[0]) || !(0.0..=depth).contains(&local[1]) {
        return Ok(OUTSIDE_LOT_FLOOR);
    }
    let heights_bytes = package.resource(floors::height_grid_key(lot_id))?;
    let heights = floors::HeightGrid::parse(&heights_bytes)?;
    let floor = heights
        .height(local, u32::try_from(-lowest)?)
        .context("missing floor height at position")? as f32;
    Ok(floor + desc.origin[1])
}

/// The floor query result for a point outside the lot.
const OUTSIDE_LOT_FLOOR: f32 = -100.0;

/// World terrain queries on an ordinary saved lot use the level-0 floor,
/// raised by `0.1875` at fountains. `kind` returns the catalog foundation
/// kind for a product or `None` if the product is missing.
pub(super) fn lot_terrain_height(
    package: &impl LotStreams,
    lot_id: u64,
    [x, z]: [f32; 2],
    kind: &mut dyn FnMut(i32) -> Result<Option<u32>>,
) -> Result<f32> {
    let ldes = package.resource(lot_description_key(lot_id))?;
    let desc = lot::parse_description(&ldes)?;
    let height = lot_ground_with(package, lot_id, &desc, [x, z])?;
    // A lot without the layer keeps the empty one TS3W builds at load.
    let Ok(bytes) = package.resource(lot::floors::deck_foundation_key(lot_id)) else {
        return Ok(height);
    };
    let bytes = std::borrow::Cow::Borrowed(&**bytes);
    let bytes = deck_bytes(bytes, desc.dimensions, desc.level_range, desc.version)?;
    let layer = lot::floors::DeckFoundationLayer::parse(&bytes)?;
    let footprint = SavedLotFootprint {
        frame: NativeGroupFrame {
            origin: desc.origin,
            heading: desc.heading,
        },
        dimensions: desc.dimensions,
        level_range: desc.level_range,
    };
    let local = footprint.local_position([x, 0., z]);
    Ok(if fountain_at(&layer, desc.level_range, local, 0, kind)? {
        height + 0.1875
    } else {
        height
    })
}

/// Distance below which a height above the floor snaps to zero.
const FLOOR_SNAP: f32 = 0.075;

/// Height of a world position above the floor of its geometric level on a saved lot.
pub(super) fn height_above_floor_on_lot(
    package: &oh_dbpf::Package,
    lot_id: u64,
    position: [f32; 3],
) -> Result<f32> {
    let (_, _, _, level) = saved_lot_point(package, lot_id, position, false)?;
    height_above_level_on_lot(package, lot_id, position, level)
}

/// Height of a world position above the floor of the given level of the lot.
pub(super) fn height_above_level_on_lot(
    package: &oh_dbpf::Package,
    lot_id: u64,
    position: [f32; 3],
    level: i32,
) -> Result<f32> {
    let (local, _, lowest, _) = saved_lot_point(package, lot_id, position, false)?;
    let description = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let desc = lot::parse_description(&description)?;
    let bytes = read_lot_resource(package, lot::floors::height_grid_key(lot_id))?;
    let heights = lot::floors::HeightGrid::parse(&bytes)?;
    let layer = u32::try_from(level - lowest)?;
    let floor = heights
        .height(local, layer)
        .context("missing floor height at position")?;
    Ok(snapped_height(position[1] - desc.origin[1], floor as f32))
}

fn snapped_height(local_y: f32, floor: f32) -> f32 {
    let height = local_y - floor;
    if height.abs() < FLOOR_SNAP {
        0.0
    } else {
        height
    }
}

/// Looks up the selected room definition at an ordinary lot's closest level.
pub(super) fn room_at_lot_position(
    package: &oh_dbpf::Package,
    lot_id: u64,
    position: [f32; 3],
    definition: i32,
) -> Result<i16> {
    Ok(lot_location_on_lot(package, lot_id, position, definition)?.2)
}

/// The lot frames read so far and the package they come from. An edit of a lot
/// mounts a new package, and the weak reference keeps the address of the old
/// one from being used again.
#[derive(Default)]
struct LotFrames {
    owner: std::sync::Weak<oh_dbpf::Package>,
    read: HashMap<u64, SavedLotFootprint>,
    order: Option<Vec<u64>>,
}

static FRAMES: Mutex<Option<LotFrames>> = Mutex::new(None);

impl LotFrames {
    /// What was read of `package`, which replaces that of another one.
    fn of<'a>(
        cached: &'a mut Option<Self>,
        package: &std::sync::Arc<oh_dbpf::Package>,
    ) -> &'a mut Self {
        let mounted = cached
            .take()
            .filter(|frames| frames.owner.as_ptr() == std::sync::Arc::as_ptr(package));
        cached.insert(mounted.unwrap_or_else(|| Self {
            owner: std::sync::Arc::downgrade(package),
            ..Self::default()
        }))
    }
}

/// Which of two lots the world lists first. `World_GetLotLocationImpl` and
/// everything else that looks for the lot of a point takes that one when the
/// frames of both hold the point.
pub(super) fn first_listed_lot(
    package: &std::sync::Arc<oh_dbpf::Package>,
    lots: [u64; 2],
) -> Result<u64> {
    let mut frames = FRAMES.lock().unwrap_or_else(PoisonError::into_inner);
    let frames = LotFrames::of(&mut frames, package);
    let order = match &frames.order {
        Some(order) => order,
        None => frames
            .order
            .insert(crate::saved_world_objects::placement_order(package)?),
    };
    let place = |lot| order.iter().position(|&id| id == lot);
    let [Some(first), Some(second)] = lots.map(place) else {
        bail!("a lot is not in the manager list");
    };
    Ok(lots[usize::from(second < first)])
}

/// Whether the saved lot's own frame holds the world X and Z, the test by
/// which `World_GetLotLocationImpl` picks the lot. [`lot_location_on_lot`]
/// derives its local position from the same frame.
pub(super) fn lot_frame_holds(
    package: &std::sync::Arc<oh_dbpf::Package>,
    lot_id: u64,
    position: [f32; 3],
) -> Result<bool> {
    let mut frames = FRAMES.lock().unwrap_or_else(PoisonError::into_inner);
    let read = &mut LotFrames::of(&mut frames, package).read;
    if let Some(frame) = read.get(&lot_id) {
        return Ok(frame.holds(position));
    }
    let bytes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let frame = SavedLotFootprint::parse(&bytes)?;
    read.insert(lot_id, frame);
    Ok(frame.holds(position))
}

/// Lot-local tile, level and room of a world position on an ordinary saved lot.
///
/// The tile is the lot-local position rounded down; the level and room follow
/// the room lookup's level selection.
pub(super) fn lot_location_on_lot(
    package: &oh_dbpf::Package,
    lot_id: u64,
    position: [f32; 3],
    definition: i32,
) -> Result<([i32; 2], i32, i16)> {
    use lot::rooms;

    let (local, dimensions, lowest, level) = saved_lot_point(package, lot_id, position, true)?;
    let bytes = room_grid(package, lot_id, definition, dimensions)?;
    let grid = rooms::parse(&bytes)?;
    ensure!(
        grid.dimensions() == dimensions,
        "room grid does not match LDES"
    );
    let layer = u32::try_from(level - lowest)?;
    let room = grid.room(local, layer).unwrap_or(0);
    Ok((local.map(|value| value.floor() as i32), level, room))
}

/// `World_GetLotLocationAtFloorImpl` returns the tile, level and room on an
/// ordinary saved lot. It selects the level with the floor test enabled.
///
/// Levels are tried from the highest down. A level qualifies when the point
/// lies above its floor less 0.075 and, above level 0, above the water surface
/// boundary. A diving lot accepts levels up to 1 at once. Otherwise the tile
/// must hold a floor. On level 0 this requires a set floor-mask sector, or any
/// position off the tile grid. Higher levels require a pattern and a set mask
/// sector. A curved pool under the point sends the search down. Only the
/// curved-pool resource fills that manager, so a lot without it never has one.
/// The lowest level is the fallback.
pub(super) fn lot_location_at_floor_on_lot(
    package: &oh_dbpf::Package,
    lot_id: u64,
    position: [f32; 3],
    definition: i32,
) -> Result<([i32; 2], i32, i16)> {
    let ([x, z], level, room) = lot_point_level(package, lot_id, position, definition, true)?;
    Ok((
        [x.floor() as i32, z.floor() as i32],
        level,
        room.unwrap_or(0),
    ))
}

mod object_placement;
use object_placement::floor_level_on_lot;
#[cfg(native_stubs)]
pub(super) use object_placement::{object_location_on_lot, RoomLocator};

/// The level search shared by the floor queries: levels from the highest
/// down, each taken when the point lies above its floor less 0.075 and,
/// above level 0, above the water boundary; with `floor_test` the tile must
/// also hold a floor. Returns the lot-local X and Z, the level and the room
/// of `definition` there (`None` off the room grid).
fn lot_point_level(
    package: &oh_dbpf::Package,
    lot_id: u64,
    position: [f32; 3],
    definition: i32,
    floor_test: bool,
) -> Result<([f32; 2], i32, Option<i16>)> {
    use crate::route_search::world_lot::LotView;

    let view = LotView::read(package, lot_id).context("missing lot description")?;
    let point = view.local(position);
    let level = view
        .floor_level_checked(point, floor_test)
        .map_err(|_| anyhow::anyhow!("cannot determine the lot floor at the position"))?;
    let dimensions = view
        .grid_dimensions()
        .map_err(|_| anyhow::anyhow!("invalid LDES dimensions"))?;
    let bytes = room_grid(package, lot_id, definition, dimensions)?;
    let grid = lot::rooms::parse(&bytes)?;
    ensure!(
        grid.dimensions() == dimensions,
        "room grid does not match LDES"
    );
    let layer = view.layer(level).context("selected level outside lot")?;
    let local = [point.x, point.z];
    Ok((local, level, grid.room(local, layer)))
}

/// The lowest level of the mounted save's lot description (`Lot+0x17C`).
pub(super) fn lot_lowest_level(lot_id: u64) -> Option<i32> {
    let key = Tgi {
        type_id: types::LDES,
        group: 0,
        instance: lot_id,
    };
    save_resource_scope::with_resource(
        &key,
        |data| Ok(lot::parse_description(data)?.level_range[0]),
    )
    .ok()
    .flatten()
}

/// `World_GetRoomIdImpl` looks up the selected room definition at a tile corner.
/// It keeps the low byte of each floored coordinate, reads it back signed,
/// and uses sector code 8 at the corner. A tile or level outside the grid gives -1.
pub(super) fn room_at_lot_tile(
    package: &oh_dbpf::Package,
    lot_id: u64,
    [x, z]: [i32; 2],
    level: i8,
    definition: i32,
) -> Result<i16> {
    use lot::rooms;

    ensure!(
        (0..4).contains(&definition),
        "room definition outside the native table"
    );
    let ldes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let description = lot::parse_description(&ldes)?;
    let [lowest, highest] = description.level_range;
    let [width, depth] = description.dimensions;
    let levels = u32::try_from(i64::from(highest) - i64::from(lowest) + 1)?;
    let bytes = room_grid(package, lot_id, definition, [width, depth, levels])?;
    let grid = rooms::parse(&bytes)?;
    Ok(room_at_tile_corner(&grid, [x, z], level, lowest))
}

fn room_at_tile_corner(
    grid: &lot::rooms::RoomGrid<'_>,
    [x, z]: [i32; 2],
    level: i8,
    lowest: i32,
) -> i16 {
    let tile = [x as i8, z as i8].map(i32::from);
    u32::try_from(i32::from(level) - lowest)
        .ok()
        .and_then(|layer| grid.room_in_sector(tile, layer, 3))
        .unwrap_or(-1)
}

/// Area in tiles of the room of the selected definition under a world
/// position on an ordinary saved lot; zero outside any room.
pub(super) fn room_area_on_lot(
    package: &oh_dbpf::Package,
    lot_id: u64,
    position: [f32; 3],
    definition: i32,
) -> Result<f32> {
    use lot::rooms;

    let (local, dimensions, lowest, level) = saved_lot_point(package, lot_id, position, true)?;
    let bytes = room_grid(package, lot_id, definition, dimensions)?;
    let grid = rooms::parse(&bytes)?;
    ensure!(
        grid.dimensions() == dimensions,
        "room grid does not match LDES"
    );
    let layer = u32::try_from(level - lowest)?;
    Ok(match grid.room(local, layer) {
        Some(room) if room != 0 => grid.area(room, layer),
        _ => 0.,
    })
}

/// The display level state of a saved lot: the level saved in its
/// description, its level range, and whether a roof starts on its highest
/// level (a lot without a roof resource has none).
pub(super) fn lot_display_levels(
    package: &oh_dbpf::Package,
    lot_id: u64,
) -> Result<crate::display_levels::DisplayLevels> {
    let ldes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let desc = lot::parse_description(&ldes)?;
    let top = desc.level_range[1];
    let roof_key = Tgi {
        type_id: types::LOT_ROOF,
        group: 0,
        instance: lot_id,
    };
    let roof_on_top = match read_lot_resource(package, roof_key) {
        Ok(bytes) => lot::parse_roof(&bytes)?
            .pieces
            .iter()
            .any(|piece| piece.floors[0] == top && top >= 0),
        Err(_) => false,
    };
    Ok(crate::display_levels::DisplayLevels::loaded(
        desc.display_level,
        desc.level_range,
        roof_on_top,
    ))
}

/// A saved lot as the rain puddles read it: floors, terrain, floor masks
/// and patterns, outdoor rooms and the sea.
pub(super) struct PuddleLot {
    package: std::sync::Arc<oh_dbpf::Package>,
    pub(super) version: u16,
    lot_id: u64,
    frame: NativeGroupFrame,
    dimensions: [u32; 2],
    level_range: [i32; 2],
    heights: Vec<u8>,
    terrain: Vec<u8>,
    mask: Vec<u8>,
    patterns: Vec<u8>,
    rooms: Vec<u8>,
    exterior: Vec<u8>,
    sea_level: Option<f32>,
    cut_by_sea: bool,
    /// Read by the first question about weather.
    roofs: std::sync::OnceLock<RoofPlan>,
    deck: std::sync::OnceLock<Deck>,
    /// Lot-local centre of the greenhouse.
    greenhouse: Option<[f32; 2]>,
}

/// Loads the puddle view of a saved lot. `None` for a diving lot, which
/// never holds puddles.
pub(super) fn puddle_lot(
    package: std::sync::Arc<oh_dbpf::Package>,
    lot_id: u64,
    sea_level: Option<f32>,
) -> Result<Option<PuddleLot>> {
    use lot::{floors, rooms};

    let read = |key| read_lot_resource(&package, key).map(|bytes| bytes.into_owned());
    let description = read(Tgi {
        type_id: types::LDES,
        group: 0,
        instance: lot_id,
    })?;
    let desc = lot::parse_description(&description)?;
    if (desc.class, desc.subtype) == (1, Some(0x50)) {
        return Ok(None);
    }
    let heights = read(floors::height_grid_key(lot_id))?;
    let mut lot = PuddleLot {
        package: package.clone(),
        version: desc.version,
        lot_id,
        frame: NativeGroupFrame {
            origin: desc.origin,
            heading: desc.heading,
        },
        dimensions: desc.dimensions,
        level_range: desc.level_range,
        terrain: read(floors::terrain_grid_key(lot_id))?,
        mask: read(floors::floor_mask_key(lot_id))?,
        patterns: read(floors::floor_pattern_key(lot_id))?,
        rooms: read(rooms::definition_key(lot_id, 0))?,
        exterior: read(rooms::classification_key(lot_id)).unwrap_or_default(),
        heights,
        sea_level,
        cut_by_sea: false,
        roofs: Default::default(),
        deck: Default::default(),
        greenhouse: None,
    };
    lot.cut_by_sea = lot.edge_below_sea();
    Ok(Some(lot))
}

impl PuddleLot {
    fn layer(&self, level: i32) -> Option<u32> {
        u32::try_from(level.checked_sub(self.level_range[0])?).ok()
    }

    fn heights(&self) -> Option<lot::floors::HeightGrid<'_>> {
        lot::floors::HeightGrid::parse(&self.heights).ok()
    }

    /// Any vertex on the edge of the ground floor lies below the sea.
    fn edge_below_sea(&self) -> bool {
        let (Some(sea), Some(heights), Some(layer)) =
            (self.sea_level, self.heights(), self.layer(0))
        else {
            return false;
        };
        let limit = f64::from(sea - self.frame.origin[1]);
        let [width, depth] = self.dimensions;
        let edge = (0..=width)
            .flat_map(|x| [[x, 0], [x, depth]])
            .chain((0..=depth).flat_map(|z| [[0, z], [width, z]]));
        edge.into_iter().any(|[x, z]| {
            heights
                .height([x as f32, z as f32], layer)
                .is_some_and(|height| height < limit)
        })
    }

    /// A floor lies on the part: always on the ground, above it where the
    /// mask bit is set and the sector has a pattern.
    fn floor_at(&self, part: crate::rain_puddles::Part) -> bool {
        if part.level == 0 {
            return true;
        }
        let Some(layer) = self.layer(part.level) else {
            return false;
        };
        let bit = part.sector.trailing_zeros() as usize;
        self.masked(part)
            && lot::floors::FloorPatterns::parse(&self.patterns)
                .ok()
                .and_then(|patterns| patterns.pattern(part.tile, layer, bit))
                .is_some_and(|pattern| pattern != 0)
    }

    fn masked(&self, part: crate::rain_puddles::Part) -> bool {
        self.layer(part.level)
            .zip(lot::floors::FloorMask::parse(&self.mask).ok())
            .and_then(|(layer, mask)| mask.sectors(part.tile, layer))
            .is_some_and(|sectors| sectors & part.sector != 0)
    }

    /// The lot's roofs. A lot whose roof table cannot be read counts as open.
    fn roofs(&self) -> &RoofPlan {
        self.roofs.get_or_init(|| {
            Roofs::read(&self.package, self.lot_id, self.dimensions)
                .map(|roofs| roofs.plan(&self.package))
                .unwrap_or_else(|error| {
                    crate::roof_volumes::name_failure(self.lot_id, &error);
                    RoofPlan::default()
                })
        })
    }

    /// Puddles keep away from the greenhouse at this world position.
    pub(super) fn set_greenhouse(&mut self, centre: Option<[f32; 3]>) {
        let footprint = SavedLotFootprint {
            frame: self.frame,
            dimensions: self.dimensions,
            level_range: self.level_range,
        };
        self.greenhouse = centre.map(|centre| footprint.local_position(centre));
    }

    /// A pool or a fountain takes up the whole tile.
    fn basin(&self, part: crate::rain_puddles::Part) -> bool {
        self.deck
            .get_or_init(|| {
                Deck::read(
                    &self.package,
                    self.lot_id,
                    self.dimensions,
                    self.level_range,
                    self.version,
                )
            })
            .material(part.tile, part.level)
            .is_ok_and(|kind| matches!(kind, Some(3 | 6)))
    }

    /// A floor above the part on any level.
    fn floored(&self, part: crate::rain_puddles::Part) -> bool {
        (part.level + 1..=self.level_range[1])
            .any(|level| self.floor_at(crate::rain_puddles::Part { level, ..part }))
    }

    fn room_at(&self, part: crate::rain_puddles::Part) -> Option<i16> {
        let layer = self.layer(part.level)?;
        lot::rooms::parse(&self.rooms).ok()?.room_in_sector(
            part.tile,
            layer,
            part.sector.trailing_zeros() as usize,
        )
    }

    fn outdoor_room(&self, room: i16) -> bool {
        room == 0
            || lot::rooms::ExteriorRooms::parse(&self.exterior)
                .is_ok_and(|exterior| exterior.contains(room))
    }
}

impl PuddleLot {
    /// The renderer can reuse one decoded set of grids for the entire
    /// lot. The point query and the scene use identical shelter rules.
    pub(super) fn ground_snow(&self, part: crate::rain_puddles::Part) -> bool {
        self.room_at(part)
            .is_some_and(|room| self.outdoor_room(room))
            && self.snow_open(part)
    }

    /// Falling leaves test the roof at and above the cell and all higher
    /// floor sectors. The sea and the wetness map do not enter this test.
    pub(super) fn uncovered_for_leaves(&self, part: crate::rain_puddles::Part) -> bool {
        let centre = crate::rain_puddles::part_centre(part.tile, part.sector);
        !self.floored(part) && !self.roofs().stops_leaves(centre, part.level)
    }

    /// Snow may lie on the part and rain may gather there: not below
    /// ground, not a ground sector sunk under the lot terrain, and not an
    /// outdoor floor sheltered by a roof or by a floor above. On the ground
    /// floor only a floor at least a metre over the sea counts as
    /// sheltered; bare ground under a roof stays open.
    fn snow_open(&self, part: crate::rain_puddles::Part) -> bool {
        part.level >= 0 && !(part.level == 0 && self.sunk(part)) && !self.sheltered(part)
    }

    /// An outdoor floor under a roof or under a floor above, but not that of
    /// a pool or fountain. On the ground floor only a floor at least a metre
    /// over the sea counts.
    fn sheltered(&self, part: crate::rain_puddles::Part) -> bool {
        use crate::rain_puddles::PuddleLot as _;

        let floor = if part.level == 0 {
            self.masked(part)
        } else {
            self.floor_at(part)
        };
        if !floor
            || !self
                .room_at(part)
                .is_some_and(|room| self.outdoor_room(room))
        {
            return false;
        }
        if self.basin(part) {
            return false;
        }
        let centre = crate::rain_puddles::part_centre(part.tile, part.sector);
        if part.level == 0 {
            let limit = self
                .sea_level
                .map(|sea| f64::from(sea - self.frame.origin[1] + 1.));
            if let (Some(floor), Some(limit)) = (self.floor(0, centre), limit) {
                if floor < limit {
                    return false;
                }
            }
        }
        self.floored(part) || self.roofs().keeps_dry(centre, part.level)
    }

    /// Both vertices of the sector's outer edge have lot terrain above the
    /// ground floor.
    fn sunk(&self, part: crate::rain_puddles::Part) -> bool {
        use crate::rain_puddles::PuddleLot as _;

        let terrain = lot::floors::TerrainGrid::parse(&self.terrain).ok();
        part.edge().into_iter().all(|[vx, vz]| {
            let vertex = [vx as f32, vz as f32];
            match (
                terrain.as_ref().and_then(|t| t.height(vertex)),
                self.floor(0, vertex),
            ) {
                (Some(ground), Some(floor)) => ground > floor,
                _ => false,
            }
        })
    }
}

/// Whether snow may lie at a world point on a saved lot, apart from a
/// greenhouse: a lot without room data holds snow everywhere; a room other
/// than room 0 or an exterior room holds none; otherwise the part of the
/// tile under the point must be open. A diving lot holds none.
pub(super) fn snow_on_lot(
    package: std::sync::Arc<oh_dbpf::Package>,
    lot_id: u64,
    position: [f32; 3],
    sea_level: Option<f32>,
) -> Result<bool> {
    if read_lot_resource(&package, lot::rooms::definition_key(lot_id, 0)).is_err() {
        return Ok(true);
    }
    let (local, _, _, level) = saved_lot_point(&package, lot_id, position, true)?;
    let (_, _, room) = lot_location_on_lot(&package, lot_id, position, 0)?;
    let Some(lot) = puddle_lot(package, lot_id, sea_level)? else {
        return Ok(false);
    };
    if room != 0 && !lot.outdoor_room(room) {
        return Ok(false);
    }
    let [width, depth] = lot.dimensions;
    let tile = [
        (local[0].floor() as i64).clamp(0, i64::from(width) - 1) as i32,
        (local[1].floor() as i64).clamp(0, i64::from(depth) - 1) as i32,
    ];
    let fraction = [local[0] - tile[0] as f32, local[1] - tile[1] as f32];
    let part = crate::rain_puddles::Part {
        level,
        tile,
        sector: crate::rain_puddles::sector(fraction),
    };
    Ok(lot.snow_open(part))
}

/// The lot wall edge attribute table read with the physics wall graph.
const WALL_ATTRIBUTE_GROUP: u32 = 0x002f_dacf;
/// Catalog wall flag of walls that collide.
const WALL_COLLIDES: u32 = 0x800;

impl PuddleLot {
    /// The boxes of the lot's walls in the lot frame: every edge of the
    /// wall graph the physics reads whose catalog product is a colliding
    /// wall (fences are other products). `modes` caches the height rule
    /// per catalog key, `None` for products that are no such wall.
    pub(super) fn wall_boxes(&self, modes: &mut HashMap<Tgi, Option<u32>>) -> Result<Vec<WallBox>> {
        Ok(self.building_surfaces(modes, false)?.0)
    }

    /// Every edge of the two wall maps TS3W searches for the wall at a
    /// sight hit, whatever its catalog product: the wall graph the physics
    /// reads and the sixth graph (group `0x2E7B01`, walls of decks and
    /// foundations), each end with its level. TS3W builds the sixth one
    /// empty for lots older than version 11, which never have it, as most
    /// lots of an installed world. A lot without the first graph fails.
    pub(super) fn wall_graph_edges(&self) -> Result<[Vec<WallGraphEdge>; 2]> {
        let mut maps = [Vec::new(), Vec::new()];
        let groups = [WALL_QUERY_GRAPH_GROUP, PLATFORM_WALL_GRAPH_GROUP];
        for (edges, group) in maps.iter_mut().zip(groups) {
            let key = Tgi {
                type_id: types::LOT_WALL,
                group,
                instance: self.lot_id,
            };
            let bytes = match self.package.stream(key)? {
                Some(bytes) => bytes,
                None if group == PLATFORM_WALL_GRAPH_GROUP => continue,
                None => anyhow::bail!("missing saved lot resource {key}"),
            };
            let graph = lot::parse_walls(&bytes)?;
            for edge in &graph.edges {
                edges.push(edge.vertices.map(|id| {
                    let vertex = &graph.vertices[&id];
                    (vertex.position, vertex.floor)
                }));
            }
        }
        Ok(maps)
    }

    /// Route rays intersect the roof itself. The sound focus only needs
    /// optional roof heights for the walls below.
    pub(super) fn building_surfaces(
        &self,
        modes: &mut HashMap<Tgi, Option<u32>>,
        require_roofs: bool,
    ) -> Result<(Vec<WallBox>, Vec<RoofPiece>)> {
        use crate::lot_walls::{wall_box, WallSegment};
        use oh_formats::catalog_wall;

        let package = &*self.package;
        let lot_key = |type_id, group| Tgi {
            type_id,
            group,
            instance: self.lot_id,
        };
        let graph = lot::parse_walls(&read_lot_resource(
            package,
            lot_key(types::LOT_WALL, WALL_QUERY_GRAPH_GROUP),
        )?)?;
        let attributes = lot::parse_wall_edge_attributes(&read_lot_resource(
            package,
            lot_key(types::LOT_WALL_ATTRIBUTES, WALL_ATTRIBUTE_GROUP),
        )?)?;
        let key_bytes = read_lot_resource(package, lot_key(types::LOT_KEYS, 0))?;
        let keys = lot::parse_key_table(&key_bytes)?;
        // A product found but unreadable fails the lot rather than dropping
        // its walls; only a product found nowhere counts as no wall.
        let mut mode_of = |key: Tgi| -> Result<Option<u32>> {
            if key.type_id != catalog_wall::TYPE {
                return Ok(None);
            }
            if let Some(&mode) = modes.get(&key) {
                return Ok(mode);
            }
            let bytes = match package.entries().iter().find(|entry| entry.tgi == key) {
                Some(entry) => Some(package.read(entry)?.into_owned()),
                None => {
                    let vfs = resources::player_vfs()?;
                    match vfs.get(&key) {
                        Some(entry) => Some(vfs.read(&entry)?.into_owned()),
                        None => None,
                    }
                }
            };
            let mode = match bytes {
                Some(bytes) => {
                    let wall = catalog_wall::parse(&bytes)?;
                    (wall.field_8c == 0 && wall.flags & WALL_COLLIDES != 0).then_some(wall.shape)
                }
                None => None,
            };
            modes.insert(key, mode);
            Ok(mode)
        };
        let roofs = WallSource::roofs(self);
        let source = WallSource {
            lot: self,
            roofs: if require_roofs {
                roofs?
            } else {
                roofs.unwrap_or_default()
            },
        };
        let mut boxes = Vec::new();
        for edge in &graph.edges {
            let Some(&key) = attributes
                .get(&edge.id)
                .and_then(|row| keys.keys.get(&row.metadata))
            else {
                continue;
            };
            let Some(mode) = mode_of(key)? else {
                continue;
            };
            let [first, second] = edge.vertices.map(|id| &graph.vertices[&id]);
            let segment = WallSegment {
                ends: [first.position, second.position],
                levels: [first.floor, second.floor],
                mode,
            };
            boxes.extend(wall_box(segment, &source));
        }
        Ok((boxes, source.roofs))
    }
}

impl PuddleLot {
    /// Floor of a level at a point, extended a storey per level beyond the
    /// lot's levels.
    fn wall_floor(&self, level: i32, point: [f32; 2]) -> Option<f64> {
        let heights = self.heights()?;
        crate::lot_walls::extended_floor(self.level_range, level, |level| {
            heights.height(point, self.layer(level)?)
        })
    }
}

/// A saved lot with its roof surfaces, as its walls read them.
struct WallSource<'a> {
    lot: &'a PuddleLot,
    /// Each roof piece with its level and the floor at its start corner.
    roofs: Vec<RoofPiece>,
}

impl WallSource<'_> {
    /// Keep unknown kinds and missing elevations for the uncertainty
    /// test on a ray crossing that piece.
    fn roofs(lot: &PuddleLot) -> Result<Vec<RoofPiece>> {
        let key = Tgi {
            type_id: types::LOT_ROOF,
            group: 0,
            instance: lot.lot_id,
        };
        let package = &*lot.package;
        let Some(bytes) = package.stream(key)? else {
            return Ok(Vec::new());
        };
        let roof = lot::parse_roof(&bytes)?;
        let mut kinds = crate::roof_volumes::Kinds::new(lot.lot_id);
        let mut roofs = Vec::new();
        let mut profiles = None;
        for piece in &roof.pieces {
            let level = piece.floors[0];
            let corner = piece.start.map(f32::floor);
            let base = lot.wall_floor(level, corner).map(|height| height as f32);
            let shape = crate::roof_surface::RoofShape {
                kind: kinds.kind(package, piece.shape_ref),
                square_ridge_x: roof.square_ridge_x,
                start: piece.start,
                end: piece.end,
                rise: piece.height,
            };
            roofs.push(RoofPiece {
                id: piece.id,
                level,
                shape,
                base,
                radial: Default::default(),
                profiles: if matches!(shape.kind, 18..=29) {
                    profiles
                        .get_or_insert_with(|| {
                            crate::roof_surface::load_profiles(roof.pagoda_curve).ok()
                        })
                        .clone()
                } else {
                    None
                },
            });
        }
        Ok(roofs)
    }
}

impl crate::lot_walls::WallFloors for WallSource<'_> {
    fn floor(&self, level: i32, point: [f32; 2]) -> Option<f64> {
        self.lot.wall_floor(level, point)
    }

    /// The highest surface over the point among the roof pieces of the
    /// wall's level; none under ground.
    fn roof(&self, level: i32, point: [f32; 2]) -> crate::lot_walls::Roof {
        use crate::lot_walls::Roof;
        use crate::roof_surface::{surface_with_profiles, Surface};
        if level < 0 {
            return Roof::None;
        }
        let size = self.lot.dimensions.map(|axis| axis as f32);
        let mut highest: Option<f32> = None;
        for piece in self.roofs.iter().filter(|piece| piece.level == level) {
            let Some(base) = piece.base else { continue };
            match surface_with_profiles(piece.shape, base, size, point, piece.profiles.as_ref()) {
                Surface::Outside => {}
                Surface::At(height) => {
                    highest = Some(highest.map_or(height, |top| top.max(height)));
                }
                Surface::Unsupported => return Roof::Unresolved,
            }
        }
        highest.map_or(Roof::None, Roof::At)
    }
}

impl crate::scene_ray::FloorLot for PuddleLot {
    fn dimensions(&self) -> [u32; 2] {
        self.dimensions
    }

    fn levels(&self) -> [i32; 2] {
        self.level_range
    }

    fn floor(&self, level: i32, point: [f32; 2]) -> Option<f64> {
        self.heights()?.height(point, self.layer(level)?)
    }

    fn has_floor(&self, level: i32, tile: [i32; 2], sector: u8) -> bool {
        self.floor_at(crate::rain_puddles::Part {
            level,
            tile,
            sector,
        })
    }

    fn frame(&self) -> ([f32; 3], f32) {
        (self.frame.origin, self.frame.heading)
    }
}

impl crate::rain_puddles::PuddleLot for PuddleLot {
    fn dimensions(&self) -> [u32; 2] {
        self.dimensions
    }

    fn top_level(&self) -> i32 {
        self.level_range[1]
    }

    fn floor(&self, level: i32, point: [f32; 2]) -> Option<f64> {
        self.heights()?.height(point, self.layer(level)?)
    }

    fn world(&self, [x, z]: [f32; 2], height: f64) -> [f32; 3] {
        let (sin, cos) = self.frame.heading.sin_cos();
        let origin = self.frame.origin;
        [
            origin[0] + cos * x + sin * z,
            origin[1] + height as f32,
            origin[2] - sin * x + cos * z,
        ]
    }

    fn open_to_sky(&self, part: crate::rain_puddles::Part) -> bool {
        let [x, z] = crate::rain_puddles::part_centre(part.tile, part.sector);
        let radius = crate::saved_native_reader::snow::GREENHOUSE_RADIUS;
        !self
            .greenhouse
            .is_some_and(|[cx, cz]| (x - cx).powi(2) + (z - cz).powi(2) < radius * radius)
            && self.snow_open(part)
    }

    fn sheltered(&self, part: crate::rain_puddles::Part) -> bool {
        PuddleLot::sheltered(self, part)
    }

    fn has_floor(&self, part: crate::rain_puddles::Part) -> bool {
        self.floor_at(part)
    }

    fn room(&self, part: crate::rain_puddles::Part) -> Option<i16> {
        self.room_at(part)
    }

    fn cut_by_sea(&self) -> bool {
        self.cut_by_sea
    }

    fn sea_level(&self) -> Option<f32> {
        self.sea_level
    }
}

/// Name, description and address keys from a saved lot's descriptor.
pub(super) fn lot_text_keys(package: &oh_dbpf::Package, lot_id: u64) -> Result<[(u64, String); 3]> {
    let bytes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let descriptor = lot::parse_description(&bytes)?;
    let [name, description, address] = descriptor.text_keys;
    let [n, d, a] = descriptor.text_ids;
    Ok([(n, name), (d, description), (a, address)])
}

/// Classification, vista and mode flags loaded from a saved lot descriptor.
pub(super) struct LotKind {
    pub(super) class: u32,
    pub(super) subtype: u32,
    pub(super) beautiful_vista: f32,
    pub(super) dimensions: [u32; 2],
    pub(super) additional_property_value: f32,
    pub(super) build_buy_enabled: bool,
    pub(super) houseboat: bool,
}

/// Origin, heading and grid size of a saved lot, from its descriptor.
pub(super) fn lot_frame(
    package: &oh_dbpf::Package,
    lot_id: u64,
) -> Result<(NativeGroupFrame, [u32; 2])> {
    let bytes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let desc = lot::parse_description(&bytes)?;
    Ok((
        NativeGroupFrame {
            origin: desc.origin,
            heading: desc.heading,
        },
        desc.dimensions,
    ))
}

pub(super) fn lot_kind(package: &oh_dbpf::Package, lot_id: u64) -> Result<LotKind> {
    let bytes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let desc = lot::parse_description(&bytes)?;
    Ok(LotKind {
        class: desc.class,
        subtype: desc.subtype.unwrap_or(0),
        beautiful_vista: desc.beautiful_vista,
        dimensions: desc.dimensions,
        additional_property_value: desc.additional_property_value,
        build_buy_enabled: desc.build_buy_enabled,
        houseboat: desc.houseboat,
    })
}

#[derive(Clone, Copy)]
pub(super) struct DoorRoomPose {
    pub(super) xz: [f32; 2],
    pub(super) level: i32,
    pub(super) octant: i32,
}

/// Rotates a cutout segment by the object's eighth turns. Odd turns mirror one
/// coordinate according to the segment direction and add the caller's pair index.
pub(super) fn rotate_door_segment([a, b]: [[f32; 2]; 2], octant: i32, index: u32) -> [[f32; 2]; 2] {
    let t = index as f32;
    let [[ax, az], [bx, bz]] = [a, b];
    let flip = (bx > ax) != (az > 0.0);
    match octant {
        1 => {
            let (x0, x1) = if flip { (az, -bz) } else { (-az, bz) };
            [[x0 + t, -ax], [x1 + t, -bx]]
        }
        2 => [[az, -ax], [bz, -bx]],
        3 => {
            let (x0, x1) = if flip { (-az, bz) } else { (az, -bz) };
            [[x0 - t, -ax], [x1 - t, -bx]]
        }
        4 => [[-ax, -az], [-bx, -bz]],
        5 => {
            let (z0, z1) = if flip { (az, -bz) } else { (-az, bz) };
            [[-ax, z0 + t], [-bx, z1 + t]]
        }
        6 => [[-az, ax], [-bz, bx]],
        7 => {
            let (x0, x1) = if flip { (az, -bz) } else { (-az, bz) };
            [[x0 + t, ax], [x1 + t, bx]]
        }
        _ => [a, b],
    }
}

/// Finds the tile and first sector on one side of a directed wall segment.
/// Diagonal segments cover two sectors. Room lookup uses the lowest one.
fn wall_side([x0, z0]: [i32; 2], [x1, z1]: [i32; 2]) -> ([i32; 2], usize) {
    use std::cmp::Ordering::*;
    match (z1.cmp(&z0), x1.cmp(&x0)) {
        (Greater, Greater) => ([x0, z0], 2),
        (Greater, Less) => ([x1, z0], 0),
        (Greater, Equal) => ([x0 - 1, z0], 1),
        (Less, Less) => ([x1, z1], 0),
        (Less, Greater) => ([x0, z1], 1),
        (Less, Equal) => ([x1, z1], 3),
        (Equal, Greater) => ([x0, z0], 0),
        (Equal, _) => ([x1, z0 - 1], 2),
    }
}

/// Samples the ordered room pairs separated by the door's directed wall cutouts.
///
/// A pair with another mode than 0 is passed over; the tall stable doors have
/// such pairs behind the ordinary ones. The original still counts them in the
/// length of its array, and what it holds there was never written.
pub(super) fn door_rooms_on_lot(
    package: &oh_dbpf::Package,
    lot_id: u64,
    pose: DoorRoomPose,
    definition: i32,
    cutouts: &[oh_formats::objd::DirectedWallCutout],
) -> Result<Vec<u32>> {
    use lot::rooms;

    ensure!(
        (0..=3).contains(&definition),
        "invalid door room definition"
    );
    let bytes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let description = lot::parse_description(&bytes)?;
    let [min, max] = description.level_range;
    let [width, depth] = description.dimensions;
    let layers = u32::try_from(i64::from(max) - i64::from(min) + 1)?;
    let layer = u32::try_from(pose.level - min)?;
    let bytes = read_lot_resource(package, rooms::definition_key(lot_id, definition))?;
    let grid = rooms::parse(&bytes)?;
    ensure!(
        grid.dimensions() == [width, depth, layers],
        "door room grid does not match LDES"
    );
    ensure!(
        pose.xz.into_iter().all(f32::is_finite),
        "invalid door placement"
    );

    ensure!((0..8).contains(&pose.octant), "invalid door rotation");
    let vertex = |point: [f32; 2]| -> Result<[i32; 2]> {
        let point = std::array::from_fn(|axis| (pose.xz[axis] + point[axis]).round_ties_even());
        ensure!(
            point
                .into_iter()
                .all(|axis| (-128.0..128.0).contains(&axis)),
            "door vertex outside native coordinate range"
        );
        Ok(point.map(|axis| axis as i32))
    };
    let mut pairs = Vec::with_capacity(cutouts.len().div_ceil(2) * 2);
    for (index, cutout) in cutouts.iter().step_by(2).enumerate() {
        if cutout.mode != 0 {
            continue;
        }
        let [start, end] =
            rotate_door_segment([cutout.start, cutout.end], pose.octant, index as u32);
        let [a, b] = [vertex(start)?, vertex(end)?];
        for (from, to) in [(a, b), (b, a)] {
            let (tile, sector) = wall_side(from, to);
            pairs.push(
                grid.room_in_sector(tile, layer, sector)
                    .map_or(0, i32::from) as u32,
            );
        }
    }
    Ok(pairs)
}

/// What tells whether a point of one lot is outside. The scripts ask this of
/// hundreds of points in one step.
#[derive(Default)]
struct OutsideLot {
    resources: std::cell::RefCell<HashMap<Tgi, std::sync::Arc<[u8]>>>,
    roofs: Option<Roofs>,
}

/// The lots asked about so far and the package they come from, as in
/// [`LotFrames`].
#[derive(Default)]
struct OutsideLots {
    owner: std::sync::Weak<oh_dbpf::Package>,
    lots: HashMap<u64, OutsideLot>,
}

static OUTSIDE: Mutex<Option<OutsideLots>> = Mutex::new(None);

/// Classifies a point inside an ordinary saved lot using its terrain, roof and room resources.
pub(super) fn position_is_outside_on_lot(
    package: &std::sync::Arc<oh_dbpf::Package>,
    lot_id: u64,
    position: [f32; 3],
) -> Result<bool> {
    let mut kept = OUTSIDE.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = kept.get_or_insert_with(OutsideLots::default);
    kept.is_outside(package, lot_id, position)
}

impl OutsideLots {
    fn is_outside(
        &mut self,
        package: &std::sync::Arc<oh_dbpf::Package>,
        lot_id: u64,
        position: [f32; 3],
    ) -> Result<bool> {
        if self.owner.as_ptr() != std::sync::Arc::as_ptr(package) {
            *self = Self {
                owner: std::sync::Arc::downgrade(package),
                ..Self::default()
            };
        }
        let lot = self.lots.entry(lot_id).or_default();
        lot.is_outside(package, lot_id, position)
    }
}

impl OutsideLot {
    fn is_outside(
        &mut self,
        package: &oh_dbpf::Package,
        lot_id: u64,
        position: [f32; 3],
    ) -> Result<bool> {
        use lot::rooms;

        let resources = &self.resources;
        let read = |key| -> Result<std::sync::Arc<[u8]>> {
            if let Some(bytes) = resources.borrow().get(&key) {
                return Ok(std::sync::Arc::clone(bytes));
            }
            let bytes: std::sync::Arc<[u8]> = read_lot_resource(package, key)?.into();
            let kept = std::sync::Arc::clone(&bytes);
            resources.borrow_mut().insert(key, kept);
            Ok(bytes)
        };
        let ([x, z], [width, depth, levels], lowest, level) =
            saved_lot_point_of(package, lot_id, position, false, read)?;
        // Only the roofs of the point's own storey count, without their eaves.
        let roofs = match &mut self.roofs {
            Some(roofs) => roofs,
            unread => unread.insert(Roofs::read(package, lot_id, [width, depth])?),
        };
        if roofs.covers(package, [x, z], level, false) {
            return Ok(false);
        }
        let primary_bytes = read(rooms::resource_key(lot_id))?;
        let secondary_bytes = read(rooms::upper_scan_key(lot_id))?;
        let primary = rooms::parse(&primary_bytes)?;
        let secondary = rooms::parse(&secondary_bytes)?;
        ensure!(
            primary.dimensions() == [width, depth, levels]
                && secondary.dimensions() == primary.dimensions(),
            "room grids do not match LDES"
        );
        for layer in u32::try_from(level - lowest)?..levels {
            let room = primary.room([x, z], layer).unwrap_or(0);
            if room != 0 {
                let classification = read(rooms::classification_key(lot_id))?;
                return Ok(rooms::ExteriorRooms::parse(&classification)?.contains(room));
            }
            if secondary.room([x, z], layer).unwrap_or(0) == 0 {
                break;
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires the Aurora Skies P01 saved world"]
fn junkyard_room_and_roof_query_resolves_saved_levels() -> Result<()> {
    let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("missing P01 save world")?;
    let package = std::sync::Arc::new(oh_dbpf::Package::open(std::path::PathBuf::from(path))?);
    let lot = 0xae66_0050_4969_0af0;
    assert!(position_is_outside_on_lot(
        &package,
        lot,
        [1002.16925, 10.972595, 1691.2676]
    )?);
    assert!(!position_is_outside_on_lot(
        &package,
        lot,
        [983.652, 11.722595, 1719.0948]
    )?);
    assert!(!position_is_outside_on_lot(
        &package,
        lot,
        [986.6253, 14.722595, 1717.5427]
    )?);
    let inside = [983.652, 11.722595, 1719.0948];
    assert_eq!(room_at_lot_position(&package, lot, inside, 0)?, 26);
    assert_eq!(room_at_lot_position(&package, lot, inside, 1)?, 26);
    assert_eq!(
        room_at_lot_position(&package, lot, inside, 2)?,
        room_at_lot_position(&package, lot, inside, -1)?
    );
    assert_eq!(
        room_at_lot_position(&package, lot, [1002.16925, 10.972595, 1691.2676], 0)?,
        0
    );
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires the Aurora Skies P01 saved world"]
fn outside_rooms_continue_above_the_ground_of_saved_lots() -> Result<()> {
    let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("missing P01 save world")?;
    let package = oh_dbpf::Package::open(std::path::PathBuf::from(path))?;
    // Goals the nightly stuck check picked in a live session, all in the air.
    for (lot, x, z, picked) in [
        (0xae66_0050_4969_05f0, 1515.4489, 1467.376, 3),
        (0xae66_0050_4969_0a40, 1193.7792, 1626.0332, 2),
        (0xae66_0050_4969_0a40, 1197.1266, 1633.5134, 4),
        (0xae66_0050_4969_0b70, 706.2868, 1181.2631, 4),
        (0xae66_0050_4969_0920, 1220.3229, 1508.7672, 2),
    ] {
        let (tile, ..) = lot_location_on_lot(&package, lot, [x, 0., z], 0)?;
        for level in 0..=picked {
            assert_eq!(
                room_at_lot_tile(&package, lot, tile, level, 0)?,
                0,
                "lot {lot:016X} at {x},{z} level {level}"
            );
        }
        // Past the saved layers there is no room at all.
        assert_eq!(room_at_lot_tile(&package, lot, tile, i8::MAX, 0)?, -1);
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires the Aurora Skies P01 saved world and installed catalog"]
fn junkyard_garage_door_preserves_directed_rooms_for_each_cutout_pair() -> Result<()> {
    let save = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("missing P01 save world")?;
    let save = oh_dbpf::Package::open(std::path::PathBuf::from(save))?;
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("missing game installation")?;
    let catalog = oh_dbpf::Package::open(
        std::path::PathBuf::from(game).join("GameData/Shared/Packages/DeltaBuild0.package"),
    )?;
    let key = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 0x0cc3,
    };
    let data = read_lot_resource(&catalog, key)?;
    let cutouts = oh_formats::objd::wall_cutouts(&data)?;
    let pose = DoorRoomPose {
        xz: [58.5, 13.5],
        level: 0,
        octant: 4,
    };
    let lot = 0xae66_0050_4969_0af0;
    assert_eq!(cutouts.len(), 8);
    assert_eq!(
        door_rooms_on_lot(&save, lot, pose, 0, &cutouts)?,
        [0, 5, 0, 5, 0, 5, 0, 5]
    );
    assert_eq!(door_rooms_on_lot(&save, lot, pose, 3, &cutouts)?, [0; 8]);
    Ok(())
}

#[cfg(test)]
#[test]
fn a_door_wall_side_follows_the_segment_direction_and_turn() {
    // Straight segments keep the sectors of the cardinal turns.
    assert_eq!(wall_side([2, 3], [3, 3]), ([2, 3], 0));
    assert_eq!(wall_side([3, 3], [2, 3]), ([2, 2], 2));
    assert_eq!(wall_side([2, 3], [2, 4]), ([1, 3], 1));
    assert_eq!(wall_side([2, 4], [2, 3]), ([2, 3], 3));
    // Diagonal segments name the lowest of the two sectors of their side.
    assert_eq!(wall_side([2, 3], [3, 4]), ([2, 3], 2));
    assert_eq!(wall_side([3, 3], [2, 4]), ([2, 3], 0));
    assert_eq!(wall_side([3, 4], [2, 3]), ([2, 3], 0));
    assert_eq!(wall_side([2, 4], [3, 3]), ([2, 3], 1));

    let segment = [[-0.5, 0.0], [0.5, 0.0]];
    assert_eq!(rotate_door_segment(segment, 0, 0), segment);
    assert_eq!(
        rotate_door_segment(segment, 2, 0),
        [[0.0, 0.5], [0.0, -0.5]]
    );
    assert_eq!(
        rotate_door_segment(segment, 4, 0),
        [[0.5, -0.0], [-0.5, -0.0]]
    );
    assert_eq!(
        rotate_door_segment(segment, 6, 0),
        [[-0.0, -0.5], [-0.0, 0.5]]
    );
    // bx > ax and az = 0 mirror the end; the pair index shifts X or Z.
    assert_eq!(
        rotate_door_segment(segment, 1, 0),
        [[0.0, 0.5], [-0.0, -0.5]]
    );
    assert_eq!(
        rotate_door_segment(segment, 1, 2),
        [[2.0, 0.5], [2.0, -0.5]]
    );
    assert_eq!(
        rotate_door_segment(segment, 3, 1),
        [[-1.0, 0.5], [-1.0, -0.5]]
    );
    assert_eq!(
        rotate_door_segment(segment, 5, 1),
        [[0.5, 1.0], [-0.5, 1.0]]
    );
    assert_eq!(
        rotate_door_segment(segment, 7, 0),
        [[0.0, -0.5], [-0.0, 0.5]]
    );
    let reversed = [[0.5, 0.0], [-0.5, 0.0]];
    assert_eq!(
        rotate_door_segment(reversed, 1, 0),
        [[-0.0, -0.5], [0.0, 0.5]]
    );
}

/// Confirms a world-space position on the only matching flat layer of a saved lot.
pub(super) fn dynamic_floor_location(
    id: u64,
    position: [f32; 3],
) -> Option<([f32; 2], SavedPlacedLocation)> {
    let key = Tgi {
        type_id: types::LDES,
        group: 0,
        instance: id,
    };
    let lot = save_resource_scope::with_resource(&key, SavedLotFootprint::parse).ok()??;
    let local = lot.local_position(position);
    let height_key = lot::floors::height_grid_key(id);
    let level = save_resource_scope::with_resource(&height_key, |bytes| {
        flat_floor_at(lot, bytes, local, position[1]).context("no unique matching flat floor")
    })
    .ok()??;
    let room = save_resource_scope::with_resource(&lot::rooms::location_key(id), |bytes| {
        lot.room(bytes, local, level)
            .context("no room at the selected floor")
    })
    .ok()??;
    Some((
        local,
        SavedPlacedLocation {
            lot: id,
            level,
            room: Some(room),
        },
    ))
}

fn flat_floor_at(
    lot: SavedLotFootprint,
    bytes: &[u8],
    local: [f32; 2],
    world_y: f32,
) -> Option<i32> {
    let word = |index: usize| {
        Some(u32::from_le_bytes(
            bytes.get(index.checked_mul(4)?..)?.first_chunk().copied()?,
        ))
    };
    let [width, depth] = lot.dimensions;
    let [low, high] = lot.level_range;
    let layers = u32::try_from(high.checked_sub(low)?.checked_add(1)?).ok()?;
    let nx = width.checked_add(1)?;
    let nz = depth.checked_add(1)?;
    if !world_y.is_finite()
        || word(0)? != 1
        || [word(1)?, word(2)?, word(3)?] != [nx, nz, layers]
        || !(0.0..width as f32).contains(&local[0])
        || !(0.0..depth as f32).contains(&local[1])
    {
        return None;
    }
    let size = (nx as usize)
        .checked_mul(nz as usize)?
        .checked_mul(layers as usize)?
        .checked_add(4)?
        .checked_mul(4)?;
    if bytes.len() != size {
        return None;
    }
    let [x, z] = local.map(|coord| coord as usize);
    let mut found = None;
    for layer in 0..layers {
        let start = 4 + (layer as usize * nx as usize + x) * nz as usize + z;
        let corners = [
            start,
            start + 1,
            start + nz as usize,
            start + nz as usize + 1,
        ];
        let floor = f32::from_bits(word(start)?);
        // A slope that brackets the requested elevation could also be a supporting surface.
        let mut below = true;
        let mut above = true;
        let mut flat = true;
        for corner in corners {
            let sample = f32::from_bits(word(corner)?);
            if !sample.is_finite() {
                return None;
            }
            let y = lot.frame.origin[1] + sample;
            below &= y < world_y;
            above &= y > world_y;
            flat &= sample == floor;
        }
        if below || above {
            continue;
        }
        if !flat || found.is_some() {
            return None;
        }
        found = Some(low.checked_add(i32::try_from(layer).ok()?)?);
    }
    found
}

/// The room grid of an object's Location.
fn saved_room_bytes(world: &oh_dbpf::Package, id: u64) -> Option<std::borrow::Cow<'_, [u8]>> {
    let key = lot::rooms::location_key(id);
    let mut entries = world.entries().iter().filter(|entry| entry.tgi == key);
    let entry = entries.next()?;
    if entries.next().is_some() {
        return None;
    }
    world.read(entry).ok()
}

/// A read-only snapshot for locating many placements on a known level.
/// The package can be released before entering any script callback.
#[cfg(native_stubs)]
pub(super) struct LotRooms {
    footprint: SavedLotFootprint,
    bytes: Option<Vec<u8>>,
}

#[cfg(native_stubs)]
impl LotRooms {
    pub(super) fn read(world: &oh_dbpf::Package, id: u64) -> Option<Self> {
        let data = read_lot_resource(
            world,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: id,
            },
        )
        .ok()?;
        Some(Self {
            footprint: SavedLotFootprint::parse(&data).ok()?,
            bytes: saved_room_bytes(world, id).map(|v| v.into_owned()),
        })
    }

    pub(super) fn locate(&self, position: [f32; 3], level: i32) -> ([f32; 2], Option<i16>) {
        let local = self.footprint.local_position(position);
        let room = self
            .bytes
            .as_deref()
            .and_then(|b| self.footprint.room(b, local, level));
        (local, room)
    }
}

/// The lot under a world position, edges included, and the point on it. Of two
/// lots that hold it TS3W takes the one that the world lists first, as
/// [`first_listed_lot`] does.
fn saved_lot_at_position<'a>(
    footprints: &HashMap<u64, SavedLotFootprint>,
    position: [f32; 3],
    order: impl FnOnce() -> Option<&'a [u64]>,
) -> Result<(u64, SavedLotFootprint, [f32; 2]), &'static str> {
    let lots = footprints.iter().filter(|(_, lot)| lot.holds(position));
    let lots: Vec<_> = lots.map(|(&id, &lot)| (id, lot)).collect();
    let (id, lot) = match lots[..] {
        [] => return Err("no_lot"),
        [only] => only,
        _ => {
            let order = order().ok_or("two_lots")?;
            let place = |id| order.iter().position(|&listed| listed == id);
            let mut listed = Vec::with_capacity(lots.len());
            for &(id, lot) in &lots {
                listed.push((place(id).ok_or("two_lots")?, id, lot));
            }
            let first = listed.into_iter().min_by_key(|&(place, ..)| place);
            first.map(|(_, id, lot)| (id, lot)).ok_or("two_lots")?
        }
    };
    Ok((id, lot, lot.local_position(position)))
}

/// Empties the Location of every object of the global manager that stands on
/// no lot, as the loader of TS3W does. Older versions of OpenHood saved a Sim
/// or a car on the street with its world coordinates and floor 0.
fn clear_street_places(
    objects: &mut [NativeObjectState],
    global_group: u64,
    footprints: &HashMap<u64, SavedLotFootprint>,
) {
    for object in objects {
        let Some(transform) = object.transform.filter(|t| t.parent.is_none()) else {
            continue;
        };
        let Some(location) = object.location.as_mut() else {
            continue;
        };
        if object.group != global_group
            || location.flags & 0x80 != 0
            || location.level == i32::MAX
            || !transform.position.iter().all(|value| value.is_finite())
        {
            continue;
        }
        let on_lot = footprints.values().any(|lot| {
            let [x, z] = lot.local_position(transform.position);
            let [width, depth] = lot.dimensions.map(|size| size as f32);
            (0.0..=width).contains(&x) && (0.0..=depth).contains(&z)
        });
        if !on_lot {
            clear_lot_place(location);
        }
    }
}

/// Gives every Sim on a lot the point under it, as the loader of TS3W does.
/// The saved one is off when the lot was turned after the world was saved.
fn follow_sims(objects: &mut [NativeObjectState], footprints: &HashMap<u64, SavedLotFootprint>) {
    for object in objects.iter_mut().filter(|object| object.spatial.sim) {
        let Some(transform) = object.transform.filter(|t| t.parent.is_none()) else {
            continue;
        };
        let Some(location) = object.location.as_mut() else {
            continue;
        };
        if location.flags & 0x80 != 0 || location.level == i32::MAX {
            continue;
        }
        // Two lots that share the point are told apart by their order later.
        let Ok((_, _, point)) = saved_lot_at_position(footprints, transform.position, || None)
        else {
            continue;
        };
        if !is_saved_point(point, [location.x, location.z]) {
            [location.x, location.z] = point;
        }
    }
}

/// Where a saved Location puts its object.
enum SavedPlace {
    /// A point on a lot, with the level and, on a roof, without a room.
    Lot {
        id: u64,
        lot: SavedLotFootprint,
        point: [f32; 2],
        level: i32,
        on_roof: bool,
    },
    /// No lot lies under the object, which keeps the level it was saved with.
    Outside { level: i32 },
    /// The Location is empty, which the reader answers without a place.
    Empty,
}

/// The place of an object as the loader of TS3W finds it: the lot and the room
/// under its Transform, the level of its Location. A refusal names the first
/// check that failed.
///
/// Of the flags only two change the place: `0x80` keeps the saved point and
/// level as they are, `0x20` stands for a roof and keeps the level. The
/// others, such as the disabled floor cutout `0x800`, say nothing about it.
///
/// Without both flags TS3W computes the level again from the floors under the
/// object and stores it when it differs. First it raises a plant by the depth
/// at which it stands in the ground, and it corrects the point of what hangs
/// on a wall by rules that are not all known. So the saved level
/// is the answer here in that case too, and [`trace_levels`] names the objects
/// where the floors under the plain Transform give another one.
fn saved_place<'a>(
    object: &NativeObjectState,
    world: &NativeObjects,
    global_group: u64,
    footprints: &HashMap<u64, SavedLotFootprint>,
    order: impl FnOnce() -> Option<&'a [u64]>,
    accepts_saved_level: impl Fn(&SavedLevel) -> bool,
) -> Result<SavedPlace, &'static str> {
    // Attached objects take the lot, level, and room from the root Location.
    let mut root = object;
    while let Some(parent) = root.transform.ok_or("no_transform")?.parent {
        // A rig bone slot binds only when the parent's rig has it.
        if parent.flags[1] != 0 && world.world_pose(root.guid).is_none() {
            return Err("parent_bone");
        }
        let handle = world.handle_for_guid(parent.guid);
        root = handle.and_then(|h| world.get(h)).ok_or("no_parent")?;
    }
    let location = root.location.ok_or("root_without_location")?;
    if crate::saved_native_reader::unplaced_location(location) {
        return Ok(SavedPlace::Empty);
    }
    if location.level == i32::MAX {
        return Err("no_level");
    }
    let position = root.world_position().ok_or("no_pose")?;
    if !position[1].is_finite() {
        return Err("no_pose");
    }
    // An attached object may belong to another group, such as a household boat
    // docked at a lot. TS3W still takes the root's Location.
    if root.group == global_group && object.group != global_group {
        return Err("child_of_global");
    }
    let saved = [location.x, location.z];
    let kept = location.flags & 0x80 != 0;
    let (id, lot, point) = match saved_lot_at_position(footprints, position, order) {
        Ok(found) => found,
        // Only a group that is a lot itself puts its objects on a lot without
        // the ground under them. A street lamp belongs to a group of the world.
        Err("no_lot") if !footprints.contains_key(&root.group) => {
            let level = object.location.map_or(location.level, |own| own.level);
            return Ok(SavedPlace::Outside { level });
        }
        Err(check) => return Err(check),
    };
    if id != root.group && footprints.contains_key(&root.group) {
        return Err("lot_of_other_group");
    }
    if !kept && !is_saved_point(point, saved) {
        return Err("saved_point");
    }
    // Without 0x80 a routing registration that contradicts the saved level
    // leaves it unresolved.
    let level = SavedLevel {
        object: root.guid,
        lot: id,
        point: saved,
        position,
        level: location.level,
    };
    if !kept && root.group != global_group && !accepts_saved_level(&level) {
        return Err("shape_level");
    }
    let [min_level, max_level] = lot.level_range;
    if !(min_level..=max_level).contains(&location.level) {
        return Err("level_range");
    }
    Ok(SavedPlace::Lot {
        id,
        lot,
        point,
        level: location.level,
        on_roof: location.flags & 0x20 != 0,
    })
}

/// The level of a saved Location without the flag that keeps it.
struct SavedLevel {
    object: u64,
    lot: u64,
    /// The saved point on the lot.
    point: [f32; 2],
    /// The world position of the Transform.
    position: [f32; 3],
    level: i32,
}

/// Whether TS3W wrote the `saved` point for an object that stands at `point`.
///
/// The two are the same, except for what hangs on or stands in a wall: its
/// point is rounded to half tiles and, on a diagonal wall, moved by up to half
/// a tile along each axis to the middle of the tile in front.
fn is_saved_point(point: [f32; 2], saved: [f32; 2]) -> bool {
    // The turn of the lot is rounded differently here than in the running
    // world, so the last digits of the two may differ.
    let differs = |a: f32, b: f32| (a - b).abs() >= 0.005;
    let same = std::iter::zip(point, saved).all(|(a, b)| !differs(a, b));
    let snapped = std::iter::zip(point, saved)
        .all(|(a, b)| !differs(b * 2.0, (b * 2.0).round()) && (a - b).abs() < 0.755);
    same || snapped
}

/// The places of the saved objects, and by name what kept the others from a
/// place or a room.
fn saved_placed_locations(
    package: &oh_dbpf::Package,
    world: &NativeObjects,
    global_group: u64,
    footprints: &HashMap<u64, SavedLotFootprint>,
    accepts_saved_level: impl Fn(&SavedLevel) -> bool,
) -> (HashMap<u64, SavedPlacedLocation>, Vec<(u64, &'static str)>) {
    let order = std::cell::OnceCell::new();
    let mut room_grids = HashMap::new();
    let mut placed = HashMap::new();
    let mut refused = Vec::new();
    for object in world.iter().filter(|object| object.location.is_some()) {
        let place = saved_place(
            object,
            world,
            global_group,
            footprints,
            || {
                order
                    .get_or_init(|| saved_world_objects::placement_order(package).ok())
                    .as_deref()
            },
            &accepts_saved_level,
        );
        let place = match place {
            Ok(SavedPlace::Lot {
                id,
                lot,
                point,
                level,
                on_roof,
            }) => {
                let rooms = room_grids
                    .entry(id)
                    .or_insert_with(|| saved_room_bytes(package, id));
                let room = if on_roof {
                    Some(0)
                } else {
                    let rooms = rooms.as_deref();
                    rooms.and_then(|bytes| lot.room(bytes, point, level))
                };
                if room.is_none() {
                    refused.push((object.guid, "room"));
                }
                SavedPlacedLocation {
                    lot: id,
                    level,
                    room,
                }
            }
            Ok(SavedPlace::Outside { level }) => SavedPlacedLocation::outside(level),
            Ok(SavedPlace::Empty) => continue,
            Err(check) => {
                refused.push((object.guid, check));
                continue;
            }
        };
        placed.insert(object.guid, place);
    }
    (placed, refused)
}

/// The depth in metres at which each plant among the objects stands in the
/// ground.
fn planted_depths(
    objects: &[saved_world_objects::SavedWorldObject],
) -> impl Fn(u64) -> Option<f32> + '_ {
    let plants: HashMap<_, _> = objects
        .iter()
        .filter_map(|object| Some((object.guid, object.plants.as_ref()?)))
        .collect();
    move |guid| crate::saved_native_reader::plant_bounds::planted_depth(plants.get(&guid)?)
}

/// Whether nothing in the lot routing or under the object speaks against the
/// level it was saved with.
fn fits_saved_level(
    routing: &SavedWorldRouting,
    package: &oh_dbpf::Package,
    planted: impl Fn(u64) -> Option<f32>,
    saved: &SavedLevel,
) -> bool {
    let &SavedLevel {
        object,
        lot,
        point,
        position,
        level,
    } = saved;
    !routing.contradicts_placement_level(lot, object, level)
        || saved_stair_level(routing, object, lot, point, level)
        // The floors under the object decide against its shapes: those under
        // its own height, or for a plant those under the ground it stands in.
        || [None, planted(object)]
            .into_iter()
            .any(|depth| floor_level_on_lot(package, lot, position, depth) == Some(level))
}

/// Names under the query trace the objects without a place or a room.
fn trace_unplaced(
    world: &NativeObjects,
    footprints: &HashMap<u64, SavedLotFootprint>,
    unplaced: &[(u64, &'static str)],
) {
    if !crate::saved_native_reader::sacs::query_trace() {
        return;
    }
    for (guid, check) in unplaced {
        let object = world.handle_for_guid(*guid).and_then(|h| world.get(h));
        let Some(object) = object else { continue };
        let own = footprints.get(&object.group);
        eprintln!(
            "PLACE_FAIL entry=saved_location object={guid:016X} group={:016X} position={:?} on_group_lot={:?} location={:?} check={check}",
            object.group,
            object.world_position(),
            own.zip(object.world_position()).map(|(lot, at)| (lot.local_position(at), lot.dimensions, lot.level_range)),
            object.location,
        );
    }
}

/// The objects on a lot whose level TS3W computes again, where `floor_level`
/// finds another one than the saved. Attached objects follow their root.
fn levels_off_the_floor(
    world: &NativeObjects,
    locations: &HashMap<u64, SavedPlacedLocation>,
    floor_level: impl Fn(u64, u64, [f32; 3]) -> Option<i32>,
) -> Vec<(u64, i32)> {
    let computed = |object: &NativeObjectState| {
        let kept = object.location?.flags & (0x80 | 0x20) != 0;
        if kept || object.transform?.parent.is_some() {
            return None;
        }
        let place = locations.get(&object.guid).filter(|place| place.lot != 0)?;
        let level = floor_level(object.guid, place.lot, object.world_position()?)?;
        (level != place.level).then_some((object.guid, level))
    };
    world.iter().filter_map(computed).collect()
}

/// Names under the query trace the objects that keep their saved level here,
/// while the floors under them give another one. This is no refusal.
fn trace_levels(
    package: &oh_dbpf::Package,
    world: &NativeObjects,
    locations: &HashMap<u64, SavedPlacedLocation>,
    planted: impl Fn(u64) -> Option<f32>,
) {
    if !crate::saved_native_reader::sacs::query_trace() {
        return;
    }
    let floor_level =
        |object, lot, position| floor_level_on_lot(package, lot, position, planted(object));
    for (guid, floor) in levels_off_the_floor(world, locations, floor_level) {
        let object = world.handle_for_guid(guid).and_then(|h| world.get(h));
        let Some(object) = object else { continue };
        eprintln!(
            "PLACE_LEVEL entry=saved_location object={guid:016X} lot={:016X} position={:?} location={:?} floor_level={floor}",
            locations[&guid].lot,
            object.world_position(),
            object.location,
        );
    }
}

fn saved_stair_level(
    routing: &SavedWorldRouting,
    object: u64,
    lot: u64,
    local: [f32; 2],
    level: i32,
) -> bool {
    let Some(stair) = routing.modular_stair(lot, object) else {
        return false;
    };
    if (stair.from.level != level && stair.to.level != level)
        || !routing.stair_portals_unchanged(lot, object)
    {
        return false;
    }
    routing.portals_for_owner(lot, object).any(|portal| {
        [portal.start, portal.end].iter().any(|endpoint| {
            endpoint.level == level
                && (endpoint.x - local[0]).abs() < 0.005
                && (endpoint.z - local[1]).abs() < 0.005
        })
    })
}

/// A world without its routing answers route queries as if nothing were in
/// the way, so the load stops when any of the routing cannot be read.
fn world_routing(
    slot: &IndexedSaveSlot,
    objects: &[SavedWorldObject],
) -> Result<SavedWorldRouting> {
    SavedWorldRouting::open_for_objects(slot, objects).context("read the world routing of the save")
}

/// The lots that a world describes, with the frame and size of each.
pub(crate) struct DescribedLots {
    ids: std::collections::BTreeSet<u64>,
    /// `None` for a lot whose description cannot be read.
    frames: HashMap<u64, Option<NativeGroupFrame>>,
    footprints: HashMap<u64, SavedLotFootprint>,
}

impl DescribedLots {
    fn read(world: &oh_dbpf::Package) -> Result<Self> {
        let mut lots = Self {
            ids: Default::default(),
            frames: HashMap::new(),
            footprints: HashMap::new(),
        };
        for entry in world
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::LDES)
        {
            let id = entry.tgi.instance;
            ensure!(
                id != 0 && id != u64::MAX && lots.ids.insert(id),
                "invalid or duplicate saved lot ID"
            );
            let bytes = world.read(entry).ok();
            let footprint = bytes.and_then(|bytes| SavedLotFootprint::parse(&bytes).ok());
            lots.frames.insert(id, footprint.map(|lot| lot.frame));
            lots.footprints.extend(footprint.map(|lot| (id, lot)));
        }
        Ok(lots)
    }
}

/// The described lots of a saved world and its group outside all of them. A
/// world where the scripts and the descriptions disagree is not loaded.
pub(crate) fn read_saved_lots(
    saved: &SavedWorldObjects,
    world: &oh_dbpf::Package,
    graph: &save_objects::SavedObjects<'_>,
) -> Result<(DescribedLots, u64)> {
    let lots = DescribedLots::read(world)?;
    ensure!(
        saved.lot_added.len() == lots.ids.len()
            && saved.lot_added.iter().all(|id| lots.ids.contains(id)),
        "saved lot manager list and lot descriptors disagree"
    );
    let global = saved_lot_groups::global_group(
        graph,
        saved
            .groups
            .iter()
            .map(|group| (group.key.instance, group.data_record)),
        &lots.ids,
    )?;
    Ok((lots, global))
}

/// The registry entries of the placed objects. `groups` holds the frame of
/// each container.
fn native_states(
    objects: &[SavedWorldObject],
    groups: &HashMap<u64, ([f32; 3], f32)>,
    lot_frames: &HashMap<u64, Option<NativeGroupFrame>>,
) -> Result<Vec<NativeObjectState>> {
    objects
        .iter()
        .map(|object| {
            let &(group_origin, group_heading) = groups
                .get(&object.group_id)
                .context("saved object group frame is unavailable")?;
            let destination_frame = match lot_frames.get(&object.group_id) {
                Some(frame) => *frame,
                None if group_origin == [0.0; 3] && group_heading == 0.0 => {
                    Some(NativeGroupFrame::default())
                }
                None => None,
            };
            Ok(NativeObjectState {
                guid: object.guid,
                group: object.group_id,
                group_origin,
                group_heading,
                destination_frame,
                spatial: object.spatial,
                lighting_dimmer: object.lighting_dimmer,
                sacs: object.sacs,
                audio: object.audio,
                catalog: object.catalog,
                preset: object.preset,
                visual: object.visual,
                slot_resource: object.slots,
                managed_record: object.script.map(|script| script.managed_record),
                location: object.location,
                transform: object.transform.as_ref().map(|transform| NativeTransform {
                    position: transform.position,
                    rotation: transform.rotation,
                    parent: transform.parent.as_ref().map(|parent| NativeParent {
                        guid: parent.object_id,
                        slot_hash: parent.slot_hash,
                        flags: parent.flags,
                    }),
                }),
            })
        })
        .collect()
}

/// What the saved components tell of the look of the objects.
fn restore_components(world: &mut NativeObjects, objects: &[SavedWorldObject]) {
    for object in objects {
        if object.effect {
            world.mark_saved_effect(object.guid);
        }
        if let Some(color) = object.lighting_color {
            world.set_light_color(object.guid, color);
        }
        if object.effect || object.sim_component {
            world.exclude_snow_scene(object.guid);
        }
        if object.model_material.is_some() || object.visual_state.is_some() {
            world.restore_appearance(
                object.guid,
                oh_world::native_objects::appearance::Appearance {
                    model_source: object.model_source,
                    saved_model_bounds: object.model_bounds,
                    ..oh_world::native_objects::appearance::Appearance::from_saved(
                        object.model_material,
                        object.visual_state,
                    )
                    .with_saved_visibility(object.visual_state_flags.unwrap_or_default())
                },
            );
        }
    }
}

fn set_visual_bindings(
    handles: &SavedNativeReader,
    objects: &[SavedWorldObject],
    signatures: &resource_substitutions::InstalledSignatures,
) -> Result<()> {
    let bindings = objects
        .iter()
        .map(|object| {
            (
                object.guid,
                signatures.visual_binding(object.catalog, object.visual, object.signatures),
            )
        })
        .collect();
    let animation_rigs = objects
        .iter()
        .filter_map(|object| {
            Some((
                object.guid,
                (object.animation_rig?, object.animation_has_controllers),
            ))
        })
        .collect();
    handles.set_visual_bindings(bindings, animation_rigs)?;
    Ok(())
}

fn set_component_records(handles: &SavedNativeReader, objects: &[SavedWorldObject]) -> Result<()> {
    handles.set_sacs_drivers(
        objects
            .iter()
            .filter(|object| object.sacs)
            .map(|object| (object.guid, object.sacs_drivers.clone()))
            .collect(),
    )?;
    handles.set_components(objects)?;
    Ok(())
}

fn saved_footprints(
    objects: &[SavedWorldObject],
) -> HashMap<u64, crate::footprints::SavedFootprint> {
    objects
        .iter()
        .filter_map(|object| Some((object.guid, object.footprint.clone()?)))
        .collect()
}

/// Whether the installed catalog differs from the one each lot was written with.
fn refreshed_lots(
    groups: &HashMap<u64, resource_substitutions::GroupSignatures>,
    signatures: Option<&resource_substitutions::InstalledSignatures>,
    substitutions: Option<&resource_substitutions::ObjnSubstitutions>,
) -> HashMap<u64, Option<bool>> {
    let lots: HashMap<u64, Option<bool>> = groups
        .iter()
        .map(|(&group_id, group)| {
            let refreshed = signatures
                .zip(substitutions)
                .and_then(|(installed, report)| {
                    resource_substitutions::lot_was_refreshed(installed, group, group_id, report)
                });
            (group_id, refreshed)
        })
        .collect();
    let count = |flag| lots.values().filter(|lot| **lot == flag).count();
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tChecked saved group refresh flags ({} refreshed, {} unchanged, {} unknown)",
        count(Some(true)),
        count(Some(false)),
        count(None)
    );
    lots
}

/// Starts the sky, its moon and the ambience of a world. `base` is the
/// installed world of a save.
fn start_sky(world: &oh_dbpf::Package, base: Option<&oh_dbpf::Package>, name: Option<&str>) {
    let world_state = world
        .entries()
        .iter()
        .find(|entry| entry.tgi == crate::lunar_cycle::WORLD_STATE_KEY)
        .and_then(|entry| world.read(entry).ok());
    let moon_day = world_state
        .as_deref()
        .and_then(crate::lunar_cycle::saved_day);
    let world_mode = world_state
        .as_deref()
        .and_then(crate::lunar_cycle::saved_world_mode)
        .unwrap_or(0);
    let sky_files = crate::clouds::state_files(world_mode, crate::clouds::world_prefix(name));
    // The world package first, then its installed base and the game's
    // packages; the shared state files lie loose in the installation.
    let find = |type_id: u32, group: u32, name: &str| -> Option<Vec<u8>> {
        let key = Tgi {
            type_id,
            group,
            instance: crate::clouds::ini_instance(name),
        };
        for package in std::iter::once(world).chain(base) {
            if let Some(entry) = package.entries().iter().find(|entry| entry.tgi == key) {
                return package.read(entry).ok().map(|bytes| bytes.into_owned());
            }
        }
        let vfs = crate::resources::player_vfs().ok()?;
        let resource = vfs.get(&key)?;
        vfs.read(&resource).ok().map(|bytes| bytes.into_owned())
    };
    let sky_map = |name: &str| {
        find(
            crate::clouds::ENVIRONMENT_TEXTURE_TYPE,
            crate::clouds::ENVIRONMENT_TEXTURE_GROUP,
            name,
        )
    };
    let sky_ini = |name: &str| {
        find(crate::clouds::SKY_INI_TYPE, 0, name).or_else(|| {
            crate::resources::game_file(&format!("GameData/Shared/NonPackaged/Ini/{name}.ini"))
        })
    };
    let (sky_weights, sky_interval) =
        crate::clouds::sky_settings(&sky_files, |name| sky_map(name).is_some(), sky_ini);
    let place = crate::clouds::Place::of(name);
    crate::clouds::read_sky(place, &sky_files, sky_map, sky_ini);
    crate::clouds::start(sky_weights, sky_interval);
    crate::saved_native_reader::ambience::start(name, moon_day, world_mode);
}

/// Each Sim component requests its outfit model as the world loads. Staging
/// runs before the world is mounted, so the outfits come from its package.
fn start_sims(handle: u32, world: &oh_dbpf::Package, objects: &[SavedWorldObject]) {
    let sims = crate::sim_models::saved_sims(
        world,
        objects
            .iter()
            .filter(|object| object.sim_component)
            .map(|object| (object.guid, object.sim_outfit)),
    );
    // The outfit's age, gender and species pick each Sim's query body.
    crate::saved_native_reader::set_saved_sim_flags(
        sims.iter()
            .map(|sim| {
                let flags = sim
                    .bytes
                    .as_deref()
                    .and_then(crate::saved_native_reader::outfit_flags);
                (sim.guid, flags)
            })
            .collect(),
    );
    // Steering keeps the flags it was saved with, whatever the outfit says.
    crate::saved_native_reader::set_saved_steering_flags(
        objects
            .iter()
            .filter(|object| object.spatial.steering)
            .map(|object| (object.guid, object.steering_flags, object.animation_rig)),
    );
    crate::sim_models::start(handle, sims);
}

pub(crate) fn stage_native_world(
    mut saved: SavedWorldObjects,
    slot: &IndexedSaveSlot,
    graph: &save_objects::SavedObjects<'_>,
) -> Result<StagedNativeWorld> {
    let signatures = resource_substitutions::player_signatures();
    let substitutions = signatures
        .as_ref()
        .map_err(|error| anyhow!("{error:#}"))
        .and_then(|signatures| {
            resource_substitutions::audit(
                &saved.substitution_requests,
                slot.active_world(),
                resources::player_vfs()?,
                signatures,
            )
        });
    let world_load_version = slot
        .installed_base()
        .and_then(resource_substitutions::world_load_version);
    if let (Ok(version), Ok(report)) = (&world_load_version, &substitutions) {
        if resource_substitutions::uses_modern_group_reader(*version) {
            resource_substitutions::substitute(&mut saved.objects, report);
        }
    }
    let deferred_catalog_changes = match (&world_load_version, &signatures) {
        (Ok(version), Ok(signatures)) if resource_substitutions::uses_modern_group_reader(*version) => {
            resources::player_vfs().ok().map(|vfs| {
                let report = deferred_scripts::inspect(
                    &saved.objects,
                    graph,
                    slot.active_world(),
                    vfs,
                    signatures,
                );
                let _ = writeln!(
                    io::stdout().lock(),
                    "BOOT_STAGE\tChecked OBJN deferred catalog scripts ({} unchanged, {} without Script, {} with another class, {} unresolved)",
                    report.unchanged,
                    report.without_script,
                    report.kept.len(),
                    report.unresolved
                );
                for kept in &report.kept {
                    let _ = writeln!(io::stdout().lock(), "SAVED_CLASS_KEPT {kept}");
                }
                report.outstanding()
            })
        }
        _ => None,
    };
    let objn_substitutions = match world_load_version {
        Ok(version) if resource_substitutions::uses_modern_group_reader(version) => substitutions
            .as_ref()
            .ok()
            .and_then(resource_substitutions::ObjnSubstitutions::confirmed_count),
        Ok(_) => None,
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Saved world group reader could not be identified: {error:#}"
            );
            None
        }
    };
    let refreshed_lots = refreshed_lots(
        &saved.group_signatures,
        signatures.as_ref().ok().copied(),
        substitutions.as_ref().ok(),
    );
    match substitutions {
        Ok(report) => {
            let _ = writeln!(
                io::stdout().lock(),
                "BOOT_STAGE\tChecked saved OBJN catalog refresh ({} direct, {} refreshed, {} substitutions, {} unresolved)",
                report.matching_signatures,
                report.refreshed_catalogs,
                report.substitutions.len(),
                report.unresolved
            );
        }
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Saved OBJN catalog refresh was not verified: {error:#}"
            );
        }
    }
    let (lots, global_object_group) = read_saved_lots(&saved, slot.active_world(), graph)?;
    let DescribedLots {
        frames: lot_frames,
        footprints: lot_footprints,
        ..
    } = lots;
    // The explicit save path uses the stock normal startup mode, in which lots are editable.
    let saved_lots = saved
        .lot_added
        .iter()
        .map(|&id| SavedLotBinding {
            id,
            editable: 1,
            reserved: 0,
        })
        .collect::<Vec<_>>();
    let groups: HashMap<_, _> = saved
        .groups
        .iter()
        .map(|group| (group.key.instance, (group.origin, group.heading)))
        .collect();
    crate::download_content::continue_after(saved.objects.iter().map(|object| object.guid));
    let mut objects = native_states(&saved.objects, &groups, &lot_frames)?;
    let new_scripts = saved.scripts_to_create();
    new_game::expect_scripts(&mut objects, &new_scripts);
    if lot_footprints.len() == saved_lots.len() {
        clear_street_places(&mut objects, global_object_group, &lot_footprints);
        follow_sims(&mut objects, &lot_footprints);
    }
    free_lost_children(&mut objects, slot_table);
    let settled = SavedWorldRouting::settle_stairs(slot.active_world(), &mut objects);
    if settled != 0 {
        let _ = writeln!(
            io::stdout().lock(),
            "BOOT_STAGE\tMoved saved stairs to their bottom slots ({settled})"
        );
    }
    let installed = slot.installed_base().unwrap_or(slot.active_world());
    let sea = SavedWorldRouting::saved_sea_level(slot.active_world(), installed)?;
    let water = sea_from(&objects, sea);
    let slots = saved_static_slots(&saved.objects, &water, slot_table, saved_resting_bone);
    let mut world = NativeObjects::from_saved_with_links(objects, slots)?;
    restore_components(&mut world, &saved.objects);
    let restored_attachments = world
        .iter()
        .filter(|object| {
            object
                .transform
                .is_some_and(|transform| transform.parent.is_some())
        })
        .filter(|object| world.world_pose(object.guid).is_some())
        .count();
    if restored_attachments != 0 {
        let _ = writeln!(
            io::stdout().lock(),
            "BOOT_STAGE\tRestored saved static attachments ({restored_attachments})"
        );
    }
    let native_payloads = slot.active_world_native_payloads()?;
    let routing = native_payloads
        .is_some()
        .then(|| world_routing(slot, &saved.objects))
        .transpose()?;
    if let Some(routing) = &routing {
        let _ = writeln!(
            io::stdout().lock(),
            "BOOT_STAGE\tDecoded saved world routing resources ({} vertices, {:?} mask, {:?} heights, {} lots)",
            routing.graph.nodes.len(),
            routing.bounds.dimensions(),
            routing.heightmap.dimensions(),
            routing.lots.len(),
        );
    } else if native_payloads.is_none() {
        let _ = writeln!(
            io::stdout().lock(),
            "BOOT_STAGE\tNo world routing: the save has no native payload table"
        );
    }
    let planted = planted_depths(&saved.objects);
    let (locations, unplaced) = if lot_footprints.len() == saved_lots.len() {
        saved_placed_locations(
            slot.active_world(),
            &world,
            global_object_group,
            &lot_footprints,
            |saved| {
                routing.as_ref().is_some_and(|routing| {
                    fits_saved_level(routing, slot.active_world(), &planted, saved)
                })
            },
        )
    } else {
        (HashMap::new(), Vec::new())
    };
    trace_unplaced(&world, &lot_footprints, &unplaced);
    trace_levels(slot.active_world(), &world, &locations, planted);
    let payloads = native_payloads
        .as_deref()
        .map(|bytes| saved_native_payloads::stage(bytes, &world, &saved.driver_owners()))
        .transpose()?
        .unwrap_or_default();
    let handles = SavedNativeReader::mount(
        world,
        saved.script_bindings(),
        payloads,
        global_object_group,
        saved_lots,
        locations,
        routing,
    )?;
    start_sky(
        slot.active_world(),
        slot.installed_base().ok(),
        slot.active_world_name(),
    );
    if let Ok(signatures) = signatures {
        let animation = refreshed_animation::resolve(
            &mut saved.objects,
            signatures,
            deferred_scripts::catalog_reader(slot.active_world(), resources::player_vfs()?),
        );
        let _ = writeln!(
            io::stdout().lock(),
            "BOOT_STAGE\tChecked saved Animation components ({animation})"
        );
        set_visual_bindings(&handles, &saved.objects, signatures)?;
    }
    handles.set_refreshed_lots(refreshed_lots)?;
    set_component_records(&handles, &saved.objects)?;
    start_sims(handles.handle(), slot.active_world(), &saved.objects);
    handles.set_footprints(saved_footprints(&saved.objects))?;
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tStaged saved native world ({} groups, {} objects, {} script bindings)",
        groups.len(),
        saved.objects.len(),
        handles.bindings().len()
    );
    Ok(StagedNativeWorld {
        reader: handles,
        objn_substitutions,
        deferred_catalog_changes,
        new_scripts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    mod lot_surfaces;
    #[cfg(native_stubs)]
    mod post_load;
    mod weather_cover;

    #[test]
    fn a_saved_lamp_keeps_the_colour_of_its_placement() -> Result<()> {
        let mut light = vec![2, 0];
        light.extend(
            [0.5_f32, 1., 0.25, 0.]
                .into_iter()
                .flat_map(f32::to_le_bytes),
        );
        let light = (0xda6c_50fd, 2, &light[..]);
        let saved = [saved_world_objects::tests::recorded(&[light])?];
        let (guid, group) = (saved[0].guid, saved[0].group_id);
        let groups = [(group, ([0.; 3], 0.))].into();
        let states = native_states(&saved, &groups, &HashMap::new())?;
        let mut world = NativeObjects::from_saved(states)?;
        restore_components(&mut world, &saved);
        assert_eq!(world.light_dimmer(guid), 0.5);
        assert_eq!(world.light_color(guid), Some([1., 0.25, 0.]));
        Ok(())
    }

    fn puddle_lot_fixture(
        package: oh_dbpf::Package,
        lot_id: u64,
        dimensions: [u32; 2],
        levels: u32,
        [mask, patterns, rooms]: [Vec<u8>; 3],
    ) -> PuddleLot {
        PuddleLot {
            package: package.into(),
            version: 0,
            lot_id,
            frame: NativeGroupFrame {
                origin: [0.; 3],
                heading: 0.,
            },
            dimensions,
            level_range: [0, levels as i32 - 1],
            heights: Vec::new(),
            terrain: Vec::new(),
            mask,
            patterns,
            rooms,
            exterior: Vec::new(),
            sea_level: None,
            cut_by_sea: false,
            roofs: Default::default(),
            deck: Default::default(),
            greenhouse: None,
        }
    }

    /// A lot older than decks has walls, but no graph for the walls of decks.
    #[cfg(native_stubs)]
    #[test]
    fn a_lot_older_than_decks_has_its_other_walls() -> Result<()> {
        let words = |words: &[u32]| -> Vec<u8> {
            words.iter().flat_map(|word| word.to_le_bytes()).collect()
        };
        let one = 1_f32.to_bits();
        let mut graph = words(&[1, 0, 4, 4, 0, 0, 0]);
        graph.extend(words(&[2, 1, 0, 0, 0, 2, one, 0, 0]));
        graph.extend(words(&[1, 0]));
        graph.extend(words(&[1, 5, 1, 0, 2, 0]));
        let key = |group| Tgi {
            type_id: types::LOT_WALL,
            group,
            instance: 7,
        };
        let lot = |group: u32| -> Result<_> {
            let mut writer = oh_dbpf::PackageWriter::new();
            writer.add(key(group), &graph, false)?;
            let package = oh_dbpf::Package::from_bytes(writer.finish()?)?;
            let grids = [Vec::new(), Vec::new(), Vec::new()];
            Ok(puddle_lot_fixture(package, 7, [3, 3], 1, grids))
        };
        let [walls, decks] = lot(WALL_QUERY_GRAPH_GROUP)?.wall_graph_edges()?;
        assert_eq!(walls, [[([0., 0.], 0), ([1., 0.], 0)]]);
        assert!(decks.is_empty());
        assert!(lot(PLATFORM_WALL_GRAPH_GROUP)?.wall_graph_edges().is_err());
        // So has a new house without the graph of the old one.
        let mut lot = lot(WALL_QUERY_GRAPH_GROUP)?;
        let gone = vec![(key(PLATFORM_WALL_GRAPH_GROUP), None)];
        lot.package = lot.package.with_overlay(gone)?.into();
        assert!(lot.wall_graph_edges()?[1].is_empty());
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn split_plant_instances_use_their_own_sector_and_signed_level() {
        let mut bytes: Vec<_> = [1u32, 1, 1, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        bytes.extend(
            [1i16, 2, 3, 4, 7, 8, 9, 10]
                .into_iter()
                .flat_map(i16::to_le_bytes),
        );
        let grid = LotRooms {
            footprint: SavedLotFootprint {
                frame: NativeGroupFrame {
                    origin: [8., 2., 4.],
                    heading: 0.,
                },
                dimensions: [1, 1],
                level_range: [-1, 0],
            },
            bytes: Some(bytes),
        };
        assert_eq!(grid.locate([8.5, 2., 4.25], 0), ([0.5, 0.25], Some(7)));
        assert_eq!(grid.locate([8.25, 2., 4.5], 0).1, Some(10));
        assert_eq!(grid.locate([8.25, 2., 4.5], -1).1, Some(4));
        // Past the far edge of the grid and past its levels.
        assert_eq!(grid.locate([9., 2., 4.5], 0).1, Some(0));
        assert_eq!(grid.locate([8.25, 2., 4.5], 1).1, Some(0));
        assert_eq!(grid.locate([8.25, 2., 4.5], -2).1, Some(0));
        let unread = LotRooms {
            bytes: None,
            ..grid
        };
        assert_eq!(unread.locate([8.25, 2., 4.5], 0).1, None);
    }

    #[test]
    fn tile_rooms_take_the_corner_sector_and_wrap_coordinates_to_a_byte() -> Result<()> {
        // 2x2 tiles, levels -1 and 0; each sector holds 100*layer + 10*x + z + sector.
        let mut bytes: Vec<u8> = [1_u32, 2, 2, 2]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        for layer in 0..2_i16 {
            for x in 0..2_i16 {
                for z in 0..2_i16 {
                    for sector in 0..4_i16 {
                        bytes.extend((100 * layer + 10 * x + z + 1000 * sector).to_le_bytes());
                    }
                }
            }
        }
        let grid = lot::rooms::parse(&bytes)?;
        let room = |tile, level| room_at_tile_corner(&grid, tile, level, -1);
        assert_eq!(room([1, 0], 0), 3110);
        assert_eq!(room([0, 1], -1), 3001);
        assert_eq!(room([257, 1], 0), 3111);
        assert_eq!(room([2, 0], 0), -1);
        assert_eq!(room([255, 0], 0), -1);
        assert_eq!(room([0, 0], 1), -1);
        assert_eq!(room([0, 0], -2), -1);
        Ok(())
    }

    fn terrain_description([low, high]: [i32; 2]) -> Vec<u8> {
        let mut ldes = 69_u16.to_le_bytes().to_vec();
        ldes.extend([0; 24]);
        ldes.extend(0_u32.to_le_bytes());
        ldes.extend([0; 8]);
        for value in [0.0_f32, 5.0, 0.0, 0.0] {
            ldes.extend(value.to_le_bytes());
        }
        for value in [2_i32, 2, low, high] {
            ldes.extend(value.to_le_bytes());
        }
        ldes.extend([0; 16]);
        for _ in 0..3 {
            ldes.extend(0_u32.to_le_bytes());
        }
        // Class, subtype, valuation fields and the version 69 lot flags.
        ldes.extend([0; 35]);
        ldes
    }

    /// A 2x2 lot at the world origin with levels 0 and 1, whose level-0
    /// floor dips to `floor` at vertex (1, 1).
    fn terrain_lot(floor: f32, water: Option<f32>, room: i16, pattern: u16) -> oh_dbpf::Package {
        let lot_id = 0x77;
        let ldes = terrain_description([0, 1]);
        let grid = |header: &[u32], values: Vec<u8>| {
            let mut bytes: Vec<u8> = header.iter().flat_map(|v| v.to_le_bytes()).collect();
            bytes.extend(values);
            bytes
        };
        let floors: Vec<u8> = (0..18)
            .map(|index| match index {
                4 => floor,
                0..=8 => 0.0_f32,
                _ => 3.0,
            })
            .flat_map(f32::to_le_bytes)
            .collect();
        let rooms: Vec<u8> = (0..32)
            .map(|index| if index == 0 { room } else { 0 })
            .flat_map(i16::to_le_bytes)
            .collect();
        let patterns: Vec<u8> = (0..32)
            .map(|index| if index == 0 { pattern } else { 0 })
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut writer = oh_dbpf::PackageWriter::new();
        let key = |type_id, group| Tgi {
            type_id,
            group,
            instance: lot_id,
        };
        writer.add(key(types::LDES, 0), &ldes, false).unwrap();
        writer
            .add(
                lot::floors::height_grid_key(lot_id),
                &grid(&[1, 3, 3, 2], floors),
                false,
            )
            .unwrap();
        writer
            .add(
                lot::rooms::resource_key(lot_id),
                &grid(&[1, 2, 2, 2], rooms),
                false,
            )
            .unwrap();
        writer
            .add(
                lot::floors::pattern_layer_key(lot_id),
                &grid(&[1, 2, 2, 2], patterns),
                false,
            )
            .unwrap();
        if pattern != 0 {
            writer
                .add(
                    lot::floors::floor_mask_key(lot_id),
                    &grid(&[1, 2, 2, 2], vec![1; 8]),
                    false,
                )
                .unwrap();
        }
        if let Some(level) = water {
            let surface = (0..9).flat_map(|_| level.to_le_bytes()).collect();
            writer
                .add(
                    lot::floors::terrain_grid_key(lot_id),
                    &grid(&[1, 3, 3], surface),
                    false,
                )
                .unwrap();
        }
        oh_dbpf::Package::from_bytes(writer.finish().unwrap()).unwrap()
    }

    /// [`terrain_lot`] with floor masks and patterns: `upper` puts a patterned,
    /// masked floor on tile (0, 0) of level 1.
    fn floored_lot(upper: bool, curved_pools: bool) -> oh_dbpf::Package {
        let base = terrain_lot(0.0, Some(-5.0), 2, 0);
        let mut writer = oh_dbpf::PackageWriter::new();
        let patterns_key = lot::floors::floor_pattern_key(0x77);
        for entry in base
            .entries()
            .iter()
            .filter(|entry| entry.tgi != patterns_key)
        {
            writer
                .add(entry.tgi, &base.read(entry).unwrap(), false)
                .unwrap();
        }
        let header = |dims: [u32; 3]| {
            let mut bytes = 1_u32.to_le_bytes().to_vec();
            dims.iter().for_each(|v| bytes.extend(v.to_le_bytes()));
            bytes
        };
        let mut mask = header([2, 2, 2]);
        mask.extend((0..8).map(|index| if index == 4 && upper { 0x03 } else { 0 }));
        let mut patterns = header([2, 2, 2]);
        patterns.extend(
            (0..32)
                .map(|index| u16::from(index == 16 && upper))
                .flat_map(u16::to_le_bytes),
        );
        writer
            .add(lot::floors::floor_mask_key(0x77), &mask, false)
            .unwrap();
        writer.add(patterns_key, &patterns, false).unwrap();
        if curved_pools {
            let key = lot::pools::resource_key(0x77);
            writer.add(key, &[1, 0, 0, 0, 0, 0, 0, 0], false).unwrap();
        }
        oh_dbpf::Package::from_bytes(writer.finish().unwrap()).unwrap()
    }

    #[test]
    fn located_floor_level_is_the_highest_level_with_a_floor_under_the_point() {
        let locate = |package: &oh_dbpf::Package| {
            lot_location_at_floor_on_lot(package, 0x77, [0.5, 8.5, 0.25], 0)
        };
        // Level 1 has a floor on the tile: the point stands on it.
        assert_eq!(locate(&floored_lot(true, false)).unwrap(), ([0, 0], 1, 0));
        // Without it the search falls through to the ground floor and its room.
        assert_eq!(locate(&floored_lot(false, false)).unwrap(), ([0, 0], 0, 2));
        // The plain room-level search picks level 1 either way.
        assert_eq!(
            lot_location_on_lot(&floored_lot(false, false), 0x77, [0.5, 8.5, 0.25], 0)
                .unwrap()
                .1,
            1
        );
        // An empty boundary table is common even on lots without a pool.
        assert_eq!(locate(&floored_lot(true, true)).unwrap(), ([0, 0], 1, 0));
    }

    #[test]
    fn a_door_passes_over_the_cutouts_of_another_mode() {
        let cutout = |start: f32, end: f32, mode| oh_formats::objd::DirectedWallCutout {
            start: [start, -0.5],
            end: [end, -0.5],
            mode,
            mask_key_index: 0,
            mask: None,
        };
        let pair = |start, end, mode| [cutout(start, end, mode), cutout(end, start, mode)];
        let pose = DoorRoomPose {
            xz: [0.5, 0.5],
            level: 0,
            octant: 0,
        };
        let package = terrain_lot(0.0, None, 2, 0);
        let rooms = |cutouts: &[_]| door_rooms_on_lot(&package, 0x77, pose, 0, cutouts).unwrap();
        let [there, back] = [(-0.5, 0.5), (0.5, -0.5)];
        let cutouts = [
            pair(there.0, there.1, 0),
            pair(there.0, there.1, 1),
            pair(back.0, back.1, 0),
        ];
        assert_eq!(rooms(&cutouts.concat()), [2, 0, 0, 2]);
    }

    /// Floors at 5 and 8 in the world, the water at `water` above the lower one.
    fn water_lot(water: f32, edit: impl FnOnce(&mut Vec<u8>)) -> oh_dbpf::Package {
        let key = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: 0x77,
        };
        let mut ldes = terrain_description([0, 1]);
        edit(&mut ldes);
        let edits = [(key, Some(ldes))];
        terrain_lot(0.0, Some(water), 2, 0)
            .with_overlay(edits)
            .unwrap()
    }

    #[test]
    fn open_water_moves_the_mark_between_the_lowest_two_levels() {
        let level = |package: &oh_dbpf::Package, y| {
            let (tile, level, room) =
                lot_location_on_lot(package, 0x77, [0.5, y, 0.25], 0).unwrap();
            assert_eq!((tile, room), ([0, 0], if level == 0 { 2 } else { 0 }));
            assert_eq!(
                room_at_lot_position(package, 0x77, [0.5, y, 0.25], 0).unwrap(),
                room
            );
            level
        };
        // The description ends in 15 bytes of flags, the kind of the lot
        // stands 20 bytes before them.
        let flags = |ldes: &Vec<u8>| ldes.len() - 15;
        // Halfway between the floors on land.
        let land = water_lot(-1.0, |_| {});
        assert_eq!([6.4, 6.6].map(|y| level(&land, y)), [0, 1]);
        // Ground under water keeps a point to 0.375 below the upper floor.
        let submerged = water_lot(1.0, |ldes| {
            let at = flags(ldes) + 9;
            ldes[at] = 1;
        });
        assert_eq!([6.6, 7.6, 7.7].map(|y| level(&submerged, y)), [0, 0, 1]);
        // A diving lot asks no water surface, an ordinary one stays below it.
        let point = 8.2;
        assert_eq!(level(&water_lot(4.0, |_| {}), point), 0);
        let diving = water_lot(4.0, |ldes| {
            let at = flags(ldes) - 20;
            ldes[at..at + 8].copy_from_slice(&[1, 0, 0, 0, 0x50, 0, 0, 0]);
        });
        assert_eq!(level(&diving, point), 1);
    }

    /// A copy of `terrain_lot` whose level 0 tile (0, 0) has fountain
    /// product 5 in the sectors of `mask` and product 9 elsewhere.
    fn fountain_lot(mask: u8) -> oh_dbpf::Package {
        let base = terrain_lot(-0.5, None, 0, 0);
        let mut writer = oh_dbpf::PackageWriter::new();
        for entry in base.entries() {
            writer
                .add(entry.tgi, &base.read(entry).unwrap(), false)
                .unwrap();
        }
        writer
            .add(
                lot::floors::deck_foundation_key(0x77),
                &deck_layer(mask),
                false,
            )
            .unwrap();
        oh_dbpf::Package::from_bytes(writer.finish().unwrap()).unwrap()
    }

    /// A 2 × 2 deck foundation layer on two levels, empty but for tile (0, 0)
    /// of level 0.
    fn deck_layer(mask: u8) -> Vec<u8> {
        let mut bytes: Vec<u8> = [1_u32, 2, 2, 2]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        for cell in 0..8 {
            for sector in 0..4 {
                let product = match (cell, mask & (1 << sector) != 0) {
                    (0, true) => 5,
                    (0, false) => 9,
                    _ => -1_i32,
                };
                bytes.extend(product.to_le_bytes());
            }
        }
        bytes
    }

    fn foundation_kinds(product: i32) -> Result<Option<u32>> {
        Ok(match product {
            5 => Some(oh_formats::catalog_foundation::FOUNTAIN),
            9 => Some(2),
            _ => None,
        })
    }

    #[test]
    fn lot_terrain_height_lifts_the_level_zero_floor_at_a_fountain() {
        let height = |package: &oh_dbpf::Package, point| {
            lot_terrain_height(package, 0x77, point, &mut foundation_kinds).unwrap()
        };
        // Without a deck foundation layer the floor is the answer.
        assert_eq!(height(&terrain_lot(-0.5, None, 1, 0), [1.0, 1.0]), 4.5);
        let fountain = fountain_lot(0xF);
        assert_eq!(height(&fountain, [1.0, 1.0]), 4.6875);
        let plain = terrain_lot(-0.5, None, 0, 0);
        assert_eq!(
            height(&fountain, [0.5, 0.25]),
            height(&plain, [0.5, 0.25]) + 0.1875
        );
        assert_eq!(height(&fountain, [1.5, 1.5]), height(&plain, [1.5, 1.5]));
    }

    #[test]
    fn lot_floor_moves_edge_points_inwards_and_answers_minus_100_outside() {
        let lot = terrain_lot(-0.5, None, 0, 0);
        let height = |point| lot_terrain_height(&lot, 0x77, point, &mut foundation_kinds).unwrap();
        // Each axis moves 0.01 inwards: -0.005 is read at 0.005 and 2.005 at 1.995.
        assert_eq!(height([-0.005, 1.0]), height([0.005, 1.0]));
        assert_eq!(height([1.0, 2.005]), height([1.0, 1.995]));
        assert_eq!(height([-0.005, 2.005]), height([0.005, 1.995]));
        assert_eq!(height([1.0, 1.0]), 4.5);
        for outside in [[-0.02, 1.0], [1.0, 2.02], [3.0, 3.0]] {
            assert_eq!(height(outside), OUTSIDE_LOT_FLOOR, "{outside:?}");
        }
    }

    #[test]
    fn fountains_are_found_by_vertex_edge_centre_or_sector() {
        let check = |mask: u8, point: [f32; 2]| {
            let bytes = deck_layer(mask);
            let layer = lot::floors::DeckFoundationLayer::parse(&bytes).unwrap();
            fountain_at(&layer, [0, 1], point, 0, &mut foundation_kinds).unwrap()
        };
        // Sector -z (1), +x (2), +z (4), -x (8) by the tile diagonals.
        assert!(check(1, [0.5, 0.25]));
        assert!(!check(1, [0.75, 0.5]));
        assert!(check(2, [0.75, 0.5]));
        assert!(check(4, [0.5, 0.75]));
        assert!(check(8, [0.25, 0.5]));
        // The centre takes all four sectors; a product of another kind stops
        // the scan but keeps the fountain found before it.
        assert!(check(1, [0.5, 0.5]));
        assert!(!check(2, [0.5, 0.5]));
        // A vertex asks each tile around it for its sectors at the vertex:
        // tile (0, 0) at its corner (1, 1) needs +x and +z.
        assert!(check(6, [1.0, 1.0]));
        assert!(!check(2, [1.0, 1.0]));
        assert!(check(9, [0.0, 0.0]));
        // An edge asks the sector on each side of it.
        assert!(check(4, [0.5, 1.0]));
        assert!(check(1, [0.5, 0.0]));
        assert!(check(2, [1.0, 0.5]));
        assert!(!check(1, [1.0, 0.5]));
        // Other levels and points off the layer find nothing.
        let bytes = deck_layer(0xF);
        let layer = lot::floors::DeckFoundationLayer::parse(&bytes).unwrap();
        assert!(!fountain_at(&layer, [0, 1], [0.5, 0.5], 1, &mut foundation_kinds).unwrap());
        assert!(!fountain_at(&layer, [0, 1], [-0.5, 0.5], 0, &mut foundation_kinds).unwrap());
    }

    #[test]
    fn lot_points_are_sea_pond_floor_or_ground_as_ts3w_classifies_them() {
        use crate::pond_water::{terrain_water, WaterWorld};
        use oh_formats::world_pond::WorldPond;

        struct Water<'a> {
            package: &'a oh_dbpf::Package,
            ponds: &'a [WorldPond],
            bridge: bool,
        }

        impl WaterWorld for Water<'_> {
            fn sea_level(&self) -> Option<f32> {
                Some(4.9)
            }

            fn ponds(&self) -> &[WorldPond] {
                self.ponds
            }

            fn ground(&self, point: [f32; 2]) -> Option<f32> {
                Some(lot_ground(self.package, 0x77, point).unwrap())
            }

            fn under_bridge(&self, _: [f32; 2]) -> bool {
                self.bridge
            }
        }

        let surface = |package: &oh_dbpf::Package, point, level, ponds: &[WorldPond], bridge| {
            if level == 0 {
                let height =
                    lot_terrain_height(package, 0x77, point, &mut foundation_kinds).unwrap();
                let world = Water {
                    package,
                    ponds,
                    bridge,
                };
                if let Some(water) = terrain_water(&world, point, height) {
                    return Some(water);
                }
            }
            Some(lot_surface(package, 0x77, point, &mut foundation_kinds).unwrap())
        };
        let classify = |package: &oh_dbpf::Package, point, level, ponds: &[WorldPond]| {
            surface(package, point, level, ponds, false)
        };
        // The lot floor lies at Y 5, above the sea at 4.9: plain lot ground.
        let dry = terrain_lot(0.0, None, 0, 0);
        assert_eq!(classify(&dry, [0.5, 0.5], 0, &[]), Some(terrain::LOT));
        // A dug floor at the vertex sinks the point below the sea.
        let dug = terrain_lot(-2.0, None, 0, 0);
        assert_eq!(classify(&dug, [1.0, 1.0], 0, &[]), Some(2));
        // A room number alone cannot raise a shallow floor above the sea.
        let shallow = terrain_lot(-0.2, None, 0, 0);
        assert_eq!(classify(&shallow, [1.0, 1.0], 0, &[]), Some(2));
        let roomed = terrain_lot(-0.2, None, 3, 0);
        assert_eq!(classify(&roomed, [1.0, 1.0], 0, &[]), Some(2));
        // At this edge a fountain raises the floor from 4.75 to 4.9375.
        let fountain = fountain_lot(15);
        assert_eq!(classify(&fountain, [0.5, 1.], 0, &[]), Some(terrain::LOT));
        // Other levels skip the sea and classify the lot's level 0.
        assert_eq!(classify(&dug, [1.0, 1.0], 1, &[]), Some(terrain::LOT));
        // A world pond whose tiles hold the point needs its water area.
        let pond = |frame: [i32; 4], water: bool| WorldPond {
            version: 5,
            water_level: 9.0,
            tiles: frame,
            centre: [0.; 2],
            geometry_version: 3,
            surface: Vec::new(),
            nodes: vec![oh_formats::world_pond::WaterNode {
                rect: frame.map(|value| value as f32),
                leaf: true,
                water,
                flags: 0,
                depth: 0,
                children: [-1; 4],
            }],
            roots: vec![vec![0]],
        };
        assert_eq!(
            classify(&dry, [0.5, 0.5], 0, &[pond([0, 0, 4, 4], true)]),
            Some(8)
        );
        let covered = [pond([0, 0, 4, 4], true)];
        assert_eq!(
            surface(&dry, [0.5, 0.5], 0, &covered, true),
            Some(terrain::LOT)
        );
        assert_eq!(classify(&dry, [0.5, 0.5], 1, &covered), Some(terrain::LOT));
        assert_eq!(surface(&dug, [1., 1.], 0, &covered, true), Some(2));
        let mut over_floor = pond([0, 0, 4, 4], true);
        over_floor.water_level = 4.8;
        assert_eq!(classify(&fountain, [0.5, 1.], 0, &[over_floor]), Some(8));
        let dry_cell = pond([0, 0, 4, 4], false);
        assert_eq!(
            classify(&dry, [0.5, 0.5], 0, &[dry_cell]),
            Some(terrain::LOT)
        );
        let far = pond([10, 10, 12, 12], true);
        assert_eq!(classify(&dry, [0.5, 0.5], 0, &[far]), Some(terrain::LOT));
        // A room with no foundation is ordinary lot ground.
        assert_eq!(classify(&roomed, [0.5, 0.25], 1, &[]), Some(terrain::LOT));
        // Water above the floor at both vertices of the sector's edge is a lot pond.
        let wet = terrain_lot(0.0, Some(0.5), 0, 0);
        assert_eq!(classify(&wet, [0.5, 0.25], 0, &[]), Some(terrain::LOT_POND));
        let low = terrain_lot(0.0, Some(-1.0), 0, 0);
        assert_eq!(classify(&low, [0.5, 0.25], 0, &[]), Some(terrain::LOT));
        // A pattern and a floor mask must match the selected sector.
        let tiled = terrain_lot(0.0, None, 0, 12);
        assert_eq!(classify(&tiled, [0.5, 0.25], 0, &[]), Some(0x20));
        assert_eq!(classify(&tiled, [0.25, 0.5], 0, &[]), Some(terrain::LOT));
    }

    #[test]
    fn floor_heights_snap_within_the_tolerance() {
        assert_eq!(snapped_height(10.05, 10.0), 0.0);
        assert_eq!(snapped_height(9.93, 10.0), 0.0);
        assert!((snapped_height(10.5, 10.0) - 0.5).abs() < 1e-6);
        assert!((snapped_height(9.5, 10.0) + 0.5).abs() < 1e-6);
    }
    use oh_dbpf::{Package, PackageWriter};
    use oh_world::native_objects::{NativeLocation, NativeSpatialComponents};

    #[test]
    fn failed_managed_release_keeps_the_same_token_for_retry() {
        let mut lease = ManagedSaveLease(42);
        assert!(!lease.release(|handle| {
            assert_eq!(handle, 42);
            false
        }));
        assert!(lease.release(|handle| handle == 42));
        assert!(lease.release(|_| panic!("a released reader cannot be released again")));
    }

    #[test]
    fn a_world_whose_routing_cannot_be_read_stops_the_load() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let slot = dir.path().join("Fixture.sims3");
        std::fs::create_dir(&slot)?;
        let mut writer = PackageWriter::new();
        writer.add(
            oh_dbpf::Tgi {
                type_id: 1,
                group: 0,
                instance: 1,
            },
            b"no routing",
            false,
        )?;
        std::fs::write(slot.join("Lost Town_0x00000001.nhd"), writer.finish()?)?;
        let slot = IndexedSaveSlot::open(&slot)?;
        let error = world_routing(&slot, &[])
            .err()
            .context("a world without routing")?;
        assert!(format!("{error:#}").starts_with("read the world routing of the save: "));
        Ok(())
    }

    /// The loader hands the box of each placement to the scene queries.
    /// Objects refreshed from a catalog that is not installed stay unread.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn saved_objects_are_measured_by_the_box_of_their_placement() -> Result<()> {
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        crate::resources::oh_xml_enable(Some(no_xml));
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let stored: Vec<_> = saved
            .objects
            .iter()
            .filter(|object| object.spatial.model && !object.spatial.sim)
            .map(|object| (object.guid, object.model_bounds))
            .collect();
        let identity = crate::world_name::for_save(&slot).ok();
        let _mount =
            save_resource_scope::mount_saved_world(slot.active_world_package(), identity, None)?;
        let _staged = stage_native_world(saved, &slot, &graph)?;
        let (mut measured, mut unread) = (0, 0);
        for (guid, bounds) in stored {
            let bounds = bounds.context("no stored box")?.corners;
            let Some(found) = crate::saved_native_reader::map_tag::measured_box(guid) else {
                unread += 1;
                continue;
            };
            let differs = std::iter::zip(found.as_flattened(), bounds.as_flattened())
                .any(|(found, stored)| (found - stored).abs() > 1e-3);
            assert!(!differs, "{guid:016X} {found:?} {bounds:?}");
            measured += 1;
        }
        eprintln!("boxes measured: {measured}, unread: {unread}");
        assert_eq!(unread, 0);
        assert!(measured > 12_000);
        Ok(())
    }

    /// Post-load asks every script object where it stands. `OPENHOOD_BOOT_SAVE`
    /// may also name a slot that OpenHood wrote.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn every_saved_script_object_answers_its_location() -> Result<()> {
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        crate::resources::oh_xml_enable(Some(no_xml));
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let objects: Vec<_> = saved
            .objects
            .iter()
            .filter(|object| object.script.is_some())
            .filter_map(|object| {
                let record = object.script?.managed_record as usize;
                let class = graph.classes().nth(graph.typed_record(record)?.0)?;
                let class = class.plain_name().unwrap_or("generic");
                Some((object.guid, object.spatial.sim, object.location?, class))
            })
            .collect();
        let identity = crate::world_name::for_save(&slot).ok();
        let _mount =
            save_resource_scope::mount_saved_world(slot.active_world_package(), identity, None)?;
        let _staged = stage_native_world(saved, &slot, &graph)?;
        let mut flags = std::collections::BTreeMap::<_, u32>::new();
        let mut unresolved = Vec::new();
        for &(guid, sim, location, class) in &objects {
            *flags.entry((sim, location.flags)).or_default() += 1;
            if crate::saved_native_reader::object_location(guid).is_none() {
                unresolved.push((guid, sim, location, class));
            }
        }
        eprintln!("{} script objects, (sim, flags): {flags:x?}", objects.len());
        for (guid, sim, location, class) in &unresolved {
            eprintln!("unresolved {guid:016X} sim {sim} {class} {location:?}");
        }
        assert!(unresolved.is_empty(), "{} unresolved", unresolved.len());
        Ok(())
    }

    /// Times a Sim that starts and stops among others on a crowded lot.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn the_stop_of_a_sim_costs_the_next_search_little() -> Result<()> {
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        assert_eq!(crate::resources::oh_xml_enable(Some(no_xml)), 1);
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let identity = crate::world_name::for_save(&slot).ok();
        let _mount =
            save_resource_scope::mount_saved_world(slot.active_world_package(), identity, None)?;
        let staged = stage_native_world(saved, &slot, &graph)?;
        staged
            .reader
            .initialize_grid(slot.active_world(), identity)?;
        for others in [0, 20, 50] {
            let [clear, start, register, stop] =
                crate::saved_native_reader::route_speed::time_sim_stops(others);
            println!(
                "SIM_STOP others={others} clear={clear:.0?} search={start:.0?} register={register:.0?} search={stop:.0?}"
            );
        }
        Ok(())
    }

    /// Plans every saved route from its follower and from the other
    /// followers' positions, timing each plan. With `OPENHOOD_ROUTE_GOLDEN`
    /// set, the exact results are written to that file when it is absent
    /// and must equal it otherwise. `OPENHOOD_ROUTE_STARTS` limits the
    /// starts per route (default 8).
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn saved_route_plans_match_the_golden_record() -> Result<()> {
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        assert_eq!(crate::resources::oh_xml_enable(Some(no_xml)), 1);
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let identity = crate::world_name::for_save(&slot).ok();
        let _mount =
            save_resource_scope::mount_saved_world(slot.active_world_package(), identity, None)?;
        let staged = stage_native_world(saved, &slot, &graph)?;
        staged
            .reader
            .initialize_grid(slot.active_world(), identity)?;
        let starts = std::env::var("OPENHOOD_ROUTE_STARTS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(8);
        let rounds: usize = std::env::var("OPENHOOD_ROUTE_ROUNDS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(1);
        let render = |records: &[crate::saved_native_reader::route_speed::PlanRecord]| {
            let mut text = String::new();
            for record in records {
                use std::fmt::Write as _;
                let _ = writeln!(
                    text,
                    "slot={} start={:?} asked={} {}",
                    record.slot, record.start, record.asked, record.text
                );
            }
            text
        };
        let mut text = String::new();
        let mut fastest: Vec<std::time::Duration> = Vec::new();
        let mut totals = Vec::new();
        for round in 0..rounds.max(1) {
            let started = std::time::Instant::now();
            let records = crate::saved_native_reader::route_speed::plan_saved_routes(starts);
            totals.push(started.elapsed());
            assert!(!records.is_empty());
            let rendered = render(&records);
            if round == 0 {
                text = rendered;
                fastest = records.iter().map(|record| record.elapsed).collect();
                for record in &records {
                    println!(
                        "ROUTE_SPEED slot={} start={:?} passes={} ms={:.3} last_ms={:.3}",
                        record.slot,
                        record.start,
                        record.passes,
                        record.elapsed.as_secs_f64() * 1e3,
                        record.last.as_secs_f64() * 1e3
                    );
                }
            } else {
                assert!(rendered == text, "round {round} planned differently");
                for (best, record) in fastest.iter_mut().zip(&records) {
                    *best = (*best).min(record.elapsed);
                }
            }
        }
        crate::native_profile::oh_native_profile_flush_v1();
        let records = &fastest;
        let total = totals.iter().min().copied().unwrap_or_default();
        let mut times = fastest.clone();
        times.sort_unstable();
        let median = times.get(times.len() / 2).copied().unwrap_or_default();
        let slowest = times.last().copied().unwrap_or_default();
        println!(
            "ROUTE_SPEED_TOTAL plans={} rounds={} total_ms={:.1} median_ms={:.3} max_ms={:.3} round_ms={:?}",
            records.len(),
            totals.len(),
            total.as_secs_f64() * 1e3,
            median.as_secs_f64() * 1e3,
            slowest.as_secs_f64() * 1e3,
            totals
                .iter()
                .map(|t| (t.as_secs_f64() * 1e3).round())
                .collect::<Vec<_>>()
        );
        assert!(!records.is_empty());
        if let Some(golden) = std::env::var_os("OPENHOOD_ROUTE_GOLDEN") {
            match std::fs::read_to_string(&golden) {
                Ok(expected) => {
                    let first = expected.lines().zip(text.lines()).position(|(a, b)| a != b);
                    assert!(
                        expected == text,
                        "plans differ from the golden record at line {first:?}"
                    );
                }
                Err(_) => std::fs::write(&golden, &text)?,
            }
        }
        Ok(())
    }

    /// Asking for the passages of a saved pool, ladder, platform or fountain
    /// again, as its script does once a player has placed it by hand, leaves
    /// them as saved.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn asking_again_keeps_the_passages_of_the_saved_helpers() -> Result<()> {
        let _mount = mount_p01()?;
        let ends = crate::saved_native_reader::route_replay::stair_ends();
        let counts = crate::saved_native_reader::route_replay::reconcile_helpers();
        println!("helpers as saved, changed and refused: {counts:?}");
        for kind in ["Pool", "Ladder", "Platform", "Fountain", "Stairs"] {
            let [kept, changed, refused] = counts[kind];
            assert!(kept > 0, "{kind}");
            assert_eq!([changed, refused], [0, 0], "{kind}");
        }
        // The ends of the stairs stay open and on their level.
        assert_eq!(ends.len(), 1024);
        let closed: Vec<_> = ends
            .iter()
            .filter(|(.., class)| !matches!(class, Some(0 | 1 | 13)))
            .collect();
        assert!(closed.is_empty(), "{closed:?}");
        let after = crate::saved_native_reader::route_replay::stair_ends();
        assert_eq!(after, ends);
        Ok(())
    }

    /// A route that may pass movable obstacles still does not cut across a
    /// staircase.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn a_line_past_obstacles_does_not_cross_a_saved_staircase() -> Result<()> {
        let _mount = mount_p01()?;
        let [clear, closed] = crate::saved_native_reader::route_replay::lines_over_stairs();
        println!("lines along stair lanes: {clear} clear, {closed} closed");
        assert_eq!([clear, closed], [0, 512]);
        Ok(())
    }

    /// The build tool's edits on every tenth modular flight of the save.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn a_rebuilt_modular_flight_is_the_saved_one_to_the_planner() -> Result<()> {
        use crate::saved_native_reader::route_replay::rebuild_flight;
        use oh_formats::lot::{parse_modular_stairs, MODULAR_STAIRS_TYPE};
        let _mount = mount_p01()?;
        let package = save_resource_scope::active_package()?.context("mounted package")?;
        let mut flights = Vec::new();
        for entry in package.entries() {
            if entry.tgi.type_id == MODULAR_STAIRS_TYPE {
                let stairs = parse_modular_stairs(&package.read(entry)?)?;
                flights.extend(stairs.into_iter().map(|stair| (entry.tgi.instance, stair)));
            }
        }
        assert_eq!(flights.len(), 188);
        let mut climbed = [0; 2];
        for (lot, stair) in flights.into_iter().step_by(10) {
            let [before, after] = rebuild_flight(lot, stair);
            climbed[0] += usize::from(before);
            climbed[1] += usize::from(after);
        }
        println!("plans over the flight before and after: {climbed:?}");
        assert!(climbed[0] > 0);
        assert_eq!(climbed[0], climbed[1]);
        Ok(())
    }

    /// Building and demolishing with the tool, through its history.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn the_stair_tool_keeps_the_passages_through_undo_and_redo() -> Result<()> {
        use crate::saved_native_reader::route_replay::flight_through_the_tool;
        use oh_formats::{lot, types};
        extern "system" fn create(_: u64, _: *const u8, _: usize) -> i32 {
            1
        }
        extern "system" fn remove(_: u64) -> i32 {
            1
        }
        let _mount = mount_p01()?;
        let _proxies = crate::object_factory::test_proxies::bind(create, remove);
        let package = save_resource_scope::active_package()?.context("mounted package")?;
        let mut tried = 0;
        for entry in package.entries() {
            if entry.tgi.type_id != lot::MODULAR_STAIRS_TYPE || tried == 5 {
                continue;
            }
            let id = entry.tgi.instance;
            let read = |type_id| {
                let key = Tgi {
                    type_id,
                    group: 0,
                    instance: id,
                };
                let entry = package.entries().iter().find(|e| e.tgi == key);
                anyhow::Ok(package.read(entry.context("missing lot resource")?)?)
            };
            if !lot::parse_description(&read(types::LDES)?)?.build_buy_enabled {
                continue;
            }
            let keys = lot::parse_key_table(&read(types::LOT_KEYS)?)?.keys;
            let groups = lot::parse_modular_stair_groups(&package.read(entry)?)?;
            // A whole storey, 4 m long. The tool refuses to build a shorter one
            // down to raised ground.
            let whole = |stair: &lot::ModularStairPlacement| {
                let (from, to) = (stair.from, stair.to);
                let run = match stair.orientation % 4 {
                    0 => to.x - from.x,
                    _ => to.z - from.z,
                };
                from.level == to.level + 1 && run.abs() == 4.
            };
            let group = groups.iter().find(|g| whole(&g.placement));
            let Some(group) = group else {
                continue;
            };
            crate::display_levels::set_active(id);
            flight_through_the_tool(id, group.placement, keys[&group.style.catalog]);
            tried += 1;
        }
        crate::display_levels::set_active(0);
        println!("{tried} flights demolished and built again");
        assert!(tried > 0);
        Ok(())
    }

    /// A session ended after build mode, because a query met the trees that
    /// it had split and joined.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn radius_queries_know_the_trees_that_build_mode_split_and_joined() -> Result<()> {
        extern "system" fn create(_: u64, _: *const u8, _: usize) -> i32 {
            1
        }
        extern "system" fn remove(_: u64) -> i32 {
            1
        }
        const HOME: u64 = 0xAE66_0050_4969_0AF0;
        let _mount = mount_p01()?;
        let _proxies = crate::object_factory::test_proxies::bind(create, remove);
        let [before, split, joined] =
            crate::saved_native_reader::tool_edit::mouse_tests::trees_through_build_mode(HOME);
        println!("trees, undecided objects and drawn: {before:?} {split:?} {joined:?}");
        assert!(split.0 > before.0);
        // Every tree that was split stays in the scene.
        assert!(split.2 > split.0 - before.0);
        // Two things of the lot have their rows in the table of the town.
        assert_eq!((before.2, joined.2), (2, split.2));
        assert!(joined.0 < split.0);
        assert_eq!([before.1, split.1, joined.1], [0; 3]);
        Ok(())
    }

    /// Selecting a product, moving, pressing and releasing the mouse buys the
    /// object and draws the wall.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn the_mouse_buys_an_object_and_draws_a_wall() -> Result<()> {
        extern "system" fn create(_: u64, _: *const u8, _: usize) -> i32 {
            1
        }
        extern "system" fn remove(_: u64) -> i32 {
            1
        }
        const HOME: u64 = 0xAE66_0050_4969_0AF0;
        let _mount = mount_p01()?;
        let _proxies = crate::object_factory::test_proxies::bind(create, remove);
        let costs = crate::saved_native_reader::tool_edit::mouse_tests::buy_and_draw(HOME);
        println!("object and wall cost {costs:?}");
        Ok(())
    }

    /// The passages that the engine gives a door follow from its slots alone.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn every_saved_door_gets_exactly_its_saved_passages() -> Result<()> {
        let _mount = mount_p01()?;
        let compared = crate::saved_native_reader::route_replay::compare_saved_doors();
        let (doors, passages, differing) = compared;
        println!(
            "{doors} doors, {passages} passages, {} differ",
            differing.len()
        );
        for line in &differing {
            println!("{line}");
        }
        assert!(doors > 100);
        assert!(differing.is_empty());
        Ok(())
    }

    /// Every twentieth door of the save is sold and replaced by a new one.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn a_new_door_opens_the_way_that_a_sold_one_closed() -> Result<()> {
        let _mount = mount_p01()?;
        let plans = crate::saved_native_reader::route_replay::replace_doors(20);
        let count = |test: &dyn Fn(usize) -> bool| (0..plans.len()).filter(|&i| test(i)).count();
        let through = [0, 1, 2].map(|n| count(&|i| plans[i].through[n]));
        let found = [0, 1, 2].map(|n| count(&|i| plans[i].found[n]));
        // Rooms that this door alone leads into.
        let closed = count(&|i| plans[i].found[0] && !plans[i].found[1]);
        let reopened = count(&|i| plans[i].found[0] && !plans[i].found[1] && plans[i].found[2]);
        println!(
            "{} doors; saved, sold, new: through {through:?}, found {found:?}",
            plans.len()
        );
        println!("{closed} rooms closed without the door, {reopened} open again");
        assert!(closed > 0);
        assert_eq!(closed, reopened);
        assert_eq!(through[1], 0);
        assert_eq!(through[0], through[2]);
        let (upstairs, raised) = (count(&|i| plans[i].upstairs), count(&|i| plans[i].raised));
        println!("{upstairs} doors upstairs, {raised} led over the storey above");
        assert!(upstairs > 0 && raised > 0);
        Ok(())
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn times_the_moves_of_a_door_on_the_largest_lot() -> Result<()> {
        let _mount = mount_p01()?;
        let timed = crate::saved_native_reader::route_replay::time_door_moves();
        let (passages, moves, tables) = timed;
        println!("{passages} passages; ms per move {moves:.1?}, per reading {tables:.1?}");
        Ok(())
    }

    /// Elevators, ladders, pools and the like, whose passages wait for an undo.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn no_plan_leads_through_an_object_that_was_sold() -> Result<()> {
        let _mount = mount_p01()?;
        let through = crate::saved_native_reader::route_replay::suspend_other_owners(60);
        println!("plans through the object before, when sold, after the undo: {through:?}");
        assert!(through[0] > 0);
        assert_eq!(through, [through[0], 0, through[0]]);
        Ok(())
    }

    /// Repeats the plans listed in `OPENHOOD_REPLAY`, a line each of
    /// `line status path_status x z level x z level goals flags mode`.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_REPLAY"]
    fn replays_traced_plans() -> Result<()> {
        use crate::{
            route_search::planner::job::PlanPoint,
            saved_native_reader::route_replay::{replay, TracedPlan},
        };
        let _mount = mount_p01()?;
        let list = std::fs::read_to_string(std::env::var("OPENHOOD_REPLAY")?)?;
        let rows: Vec<Vec<&str>> = list.lines().map(|l| l.split(' ').collect()).collect();
        let plans = rows
            .iter()
            .map(|r| {
                let point = |i: usize| -> Result<PlanPoint> {
                    Ok(PlanPoint {
                        x: r[i].parse()?,
                        z: r[i + 1].parse()?,
                        level: r[i + 2].parse()?,
                    })
                };
                Ok(TracedPlan {
                    start: point(3)?,
                    goal: point(6)?,
                    flags: u32::from_str_radix(r[10], 16)?,
                    mode: r[11].parse()?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        replay(&plans, |index, done| {
            let row = &rows[index];
            println!(
                "REPLAY {} live={}/{} now={:?} lots={:X?} goal={:X?} nodes={} trace={}",
                row[0],
                row[1],
                row[2],
                done.status,
                done.lots,
                done.goal_cell,
                done.nodes.len(),
                done.trace
            );
            if std::env::var_os("OPENHOOD_REPLAY_NODES").is_some() {
                for node in done.nodes {
                    println!("  NODE {node:X?}");
                }
                match done.smoothed {
                    Ok(paths) => {
                        for path in paths {
                            println!("  SMOOTH {:08X} {:?}", path.hash, path.nodes);
                        }
                    }
                    Err(_) => println!("  SMOOTH refused"),
                }
            }
        });
        Ok(())
    }

    /// The live run answered 16 to these plans between the ground beside
    /// the played Sim's house and its first floor.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn the_played_sim_walks_in_and_out_of_her_house() -> Result<()> {
        use crate::{
            route_search::planner::job::PlanPoint,
            saved_native_reader::route_replay::{replay, TracedPlan},
        };
        let _mount = mount_p01()?;
        let at = |x, z, level| PlanPoint { x, z, level };
        let room = at(968.6701, 1720.2648, 1);
        let plans: Vec<_> = [at(967.2051, 1689.749, 0), at(1006.2414, 1689.765, 0)]
            .into_iter()
            .flat_map(|yard| [(yard, room), (room, yard)])
            .map(|(start, goal)| TracedPlan {
                start,
                goal,
                flags: 0x0100_8000,
                mode: 3,
            })
            .collect();
        let mut failed = Vec::new();
        replay(&plans, |index, done| {
            let climbs = done.nodes.windows(2).any(|n| n[0].1 != n[1].1);
            if done.status != Ok(0) || !climbs {
                failed.push((index, done.status, done.trace));
            }
        });
        assert!(failed.is_empty(), "{failed:#?}");
        Ok(())
    }

    /// Sims of the scout-o session who stood upstairs on a lot for 51 hours
    /// while every plan home was refused: where they stood and their home.
    const LOCKED_IN: [(&str, u64, [f32; 3], u64); 14] = [
        (
            "Gundrun Beaker",
            0x8B09_0051_4BB8_3D70,
            [1222.6989, 11.7706, 1455.9717],
            0xAE66_0050_4969_09B0,
        ),
        (
            "Bjorn Beaker",
            0x880F_00E0_9466_D5A0,
            [1222.0116, 11.7706, 1458.2452],
            0xAE66_0050_4969_09B0,
        ),
        (
            "Jessie Clark",
            0x8B09_0051_4BB8_3E00,
            [1214.3436, 11.7706, 1457.5975],
            0xAE66_0050_4969_09A0,
        ),
        (
            "Wanda Clark",
            0x8B09_0051_4BB8_3E20,
            [1214.4436, 11.7706, 1455.3635],
            0xAE66_0050_4969_09A0,
        ),
        (
            "Stefan Svard",
            0x8B09_0051_4BB8_3BC0,
            [1484.4498, 11.7317, 1420.1443],
            0xAE66_0050_4969_0920,
        ),
        (
            "Stein Svard",
            0x8B09_0051_4BB8_3BE0,
            [1482.717, 11.7317, 1420.0736],
            0xAE66_0050_4969_0920,
        ),
        (
            "Viktor Valquist",
            0x8B09_0051_4BB8_3C10,
            [1502.7609, 11.1, 1688.1655],
            0xAE66_0050_4969_0910,
        ),
        (
            "Jesper Sandstrom",
            0x8B09_0051_4BB8_3C30,
            [1502.8693, 11.1, 1688.8135],
            0xAE66_0050_4969_0910,
        ),
        (
            "Edvin Oss",
            0x8B09_0051_4BB8_3B70,
            [1141.7426, 11.7409, 1634.8141],
            0xAE66_0050_4969_0A40,
        ),
        (
            "Josefin Oss",
            0x8B09_0051_4BB8_3B50,
            [1140.3888, 11.7409, 1631.9811],
            0xAE66_0050_4969_0A40,
        ),
        (
            "Arvid Oss",
            0x8B09_0051_4BB8_3B90,
            [1140.3619, 11.7409, 1634.4413],
            0xAE66_0050_4969_0A40,
        ),
        (
            "Andrea Hallur",
            0x8B09_0051_4BB8_38F0,
            [1497.9185, 14.7294, 1627.5472],
            0xAE66_0050_4969_0C00,
        ),
        (
            "Lara Hallur",
            0x8B09_0051_4BB8_38D0,
            [1508.2092, 14.7294, 1628.8525],
            0xAE66_0050_4969_0C00,
        ),
        (
            "Martina Frimann",
            0x8B09_0051_4BB8_3AB0,
            [1437.1858, 11.7, 1576.0542],
            0xAE66_0050_4969_0640,
        ),
    ];

    /// `GoHome` ends with a plan to the home lot as a whole.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn sims_upstairs_on_a_strange_lot_find_a_route_home() -> Result<()> {
        use crate::saved_native_reader::{create_routes, plan_route_from_point, with_route};
        let _mount = mount_p01()?;
        let mut refused = Vec::new();
        for (name, sim, start, home) in LOCKED_IN {
            let route = create_routes::create(sim, 0x2110);
            with_route(route, |route| {
                route.set_option(0x1000_0008_20A1_4510, true, false);
                route.set_option(2, true, true);
            });
            let shape = oh_formats::save_native::route::DestinationShape::Lot { lot_id: home };
            assert!(create_routes::add(route, 0, 1.0, Some(None), shape));
            let answer = plan_route_from_point(route, start);
            let status = u32::from_le_bytes(answer[..4].try_into()?);
            println!("HOME {name} status={status}");
            if status != 1 {
                refused.push((name, status));
            }
        }
        assert!(refused.is_empty(), "{refused:?}");
        Ok(())
    }

    /// The scripts of a pool edge ask this before a Sim crosses it.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn script_segments_are_answered_on_every_saved_lot() -> Result<()> {
        let _mount = mount_p01()?;
        let (codes, stopped) = crate::saved_native_reader::route_replay::blocker_answers();
        println!("codes {codes:?}, stopped by a Sim {stopped}");
        assert_eq!(codes[9], 0, "refused");
        assert!(codes[0] > 0 && codes[3] > 0 && codes[4] > 0, "{codes:?}");
        assert!(stopped > 0);
        Ok(())
    }

    /// Times the position of every named slot, on the saved world and after
    /// edits of its portals. With `OPENHOOD_SLOT_GOLDEN` set, the exact
    /// answers are written to that file when it is absent and must equal it
    /// otherwise. `OPENHOOD_SLOT_STRIDE` thins the owners without a portal
    /// after the edits (default 40).
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn saved_slot_positions_match_the_golden_record() -> Result<()> {
        let (staged, _mount) = mount_p01()?;
        let stride = std::env::var("OPENHOOD_SLOT_STRIDE")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(40);
        let text = crate::saved_native_reader::rooms::slot_speed::record_slot_positions(stride);
        println!(
            "SLOT_SPEED unsupported={:?}",
            staged.reader.unsupported_calls()?
        );
        if let Some(golden) = std::env::var_os("OPENHOOD_SLOT_GOLDEN") {
            match std::fs::read_to_string(&golden) {
                Ok(expected) => {
                    let first = expected.lines().zip(text.lines()).position(|(a, b)| a != b);
                    assert!(
                        expected == text,
                        "slots differ from the golden record at line {first:?}"
                    );
                }
                Err(_) => std::fs::write(&golden, &text)?,
            }
        }
        Ok(())
    }

    /// Times range queries after edits of the saved world. Each answer must
    /// equal the one that evaluates every record afresh.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn saved_range_queries_answer_as_the_reference_after_every_edit() -> Result<()> {
        let _mount = mount_p01()?;
        crate::saved_native_reader::query_speed::time_range_queries();
        Ok(())
    }

    /// Times sight queries after edits of the saved world.
    /// `OPENHOOD_SIGHT_GOLDEN` names a file the answers are written to, or
    /// compared with when it exists.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn saved_sight_queries_answer_as_a_fresh_scene_after_every_edit() -> Result<()> {
        let _mount = mount_p01()?;
        let text = crate::saved_native_reader::query_speed::time_sight_queries();
        if let Some(golden) = std::env::var_os("OPENHOOD_SIGHT_GOLDEN") {
            match std::fs::read_to_string(&golden) {
                Ok(expected) => assert!(expected == text, "sight answers differ"),
                Err(_) => std::fs::write(&golden, &text)?,
            }
        }
        Ok(())
    }

    /// Times the looks of all saved Sims while they play clips.
    /// `OPENHOOD_LOOK_GOLDEN` names a file the joints are written to, or
    /// compared with when it exists.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn saved_sims_look_as_the_golden_record() -> Result<()> {
        let (staged, _mount) = mount_p01()?;
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let sims = saved.objects.iter().filter(|object| object.sim_component);
        let sims = crate::sim_models::saved_sims(
            slot.active_world(),
            sims.map(|object| (object.guid, object.sim_outfit)),
        );
        let mut server =
            oh_assets::AssetServer::new(crate::resources::open_player_vfs()?, 3, 256 << 20)?;
        oh_assets::character_assembly::register(&mut server)?;
        let owner = staged.reader.handle();
        let _jobs = crate::sim_models::begin(owner, sims.iter().map(|sim| sim.guid));
        crate::sim_models::assemble(&server, owner, &sims);
        let text = crate::saved_native_reader::look_at::pass_speed::record(900);
        if let Some(golden) = std::env::var_os("OPENHOOD_LOOK_GOLDEN") {
            match std::fs::read_to_string(&golden) {
                Ok(expected) => assert!(expected == text, "looks differ"),
                Err(_) => std::fs::write(&golden, &text)?,
            }
        }
        Ok(())
    }

    /// Times lot queries after edits of the saved world. `OPENHOOD_LOT_GOLDEN`
    /// names a file the answers are written to, or compared with when it exists.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn saved_lot_queries_answer_as_the_reference_after_every_edit() -> Result<()> {
        let _mount = mount_p01()?;
        let text = crate::saved_native_reader::query_speed::time_lot_queries();
        if let Some(golden) = std::env::var_os("OPENHOOD_LOT_GOLDEN") {
            match std::fs::read_to_string(&golden) {
                Ok(expected) => assert!(expected == text, "lot answers differ"),
                Err(_) => std::fs::write(&golden, &text)?,
            }
        }
        Ok(())
    }

    /// A session once ended because a script switched the lane of a platform.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn every_kind_of_saved_footprint_can_be_switched() -> Result<()> {
        let _mount = mount_p01()?;
        crate::saved_native_reader::footprints::saved_switches::switch_every_kind();
        Ok(())
    }

    /// Mounts the save in `OPENHOOD_BOOT_SAVE` with its routing grid.
    fn mount_p01() -> Result<(StagedNativeWorld, impl Sized)> {
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        // Bound once for the process, so a second test finds it taken.
        crate::resources::oh_xml_enable(Some(no_xml));
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let identity = crate::world_name::for_save(&slot).ok();
        let mount =
            save_resource_scope::mount_saved_world(slot.active_world_package(), identity, None)?;
        let staged = stage_native_world(saved, &slot, &graph)?;
        staged
            .reader
            .initialize_grid(slot.active_world(), identity)?;
        Ok((staged, mount))
    }

    /// The `scout-q` run refused this query for objects beside roofs of
    /// kinds that only the shared roof outline knows.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn every_saved_object_is_inside_or_outside() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let guids: Vec<_> = saved_world_objects::parse(slot.active_world(), &graph)?
            .objects
            .iter()
            .map(|object| object.guid)
            .collect();
        let _mounted = mount_p01()?;
        let mut counts = [0; 2];
        let mut refused = Vec::new();
        for guid in guids {
            let position = crate::saved_native_reader::object_position(guid);
            match crate::saved_native_reader::outside(position) {
                Ok(outside) => counts[usize::from(outside)] += 1,
                Err(check) => refused.push(format!("{guid:016X} {position:?} {check}")),
            }
        }
        eprintln!("inside {}, outside {}", counts[0], counts[1]);
        assert!(refused.is_empty(), "{} {refused:#?}", refused.len());
        assert!(counts.iter().all(|&count| count > 1000), "{counts:?}");
        // One roof of every kind in the save: the middle of its footprint,
        // and a point under its eaves 0.25 m past the wall or the tip.
        for (kind, middle, eaves) in [
            (1, [1501.31, 15.04, 1468.05], [1499.31, 15.04, 1461.08]),
            (2, [1450.65, 24.03, 1498.18], [1446.09, 24.03, 1499.49]),
            (3, [1451.53, 15.03, 1488.57], [1443.60, 15.03, 1490.84]),
            (5, [1003.01, 14.33, 1558.26], [1001.90, 14.33, 1555.74]),
            (6, [1486.77, 17.22, 1689.78], [1482.83, 17.22, 1687.12]),
            (10, [1416.27, 14.29, 1472.21], [1413.73, 14.28, 1466.50]),
            (13, [1549.28, 15.04, 1628.51], [1548.18, 15.54, 1624.40]),
        ] {
            let outside = crate::saved_native_reader::outside;
            assert_eq!(outside(middle), Ok(false), "roof of kind {kind}");
            assert_eq!(outside(eaves), Ok(true), "eaves of kind {kind}");
        }
        Ok(())
    }

    /// Two Sims of the save stood beside these flights for 48 game hours:
    /// without slots a flight has no lanes and its script reports it as full.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn the_lanes_of_a_saved_stair_are_named_placed_and_free() -> Result<()> {
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        assert_eq!(crate::resources::oh_xml_enable(Some(no_xml)), 1);
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let identity = crate::world_name::for_save(&slot).ok();
        let _mount =
            save_resource_scope::mount_saved_world(slot.active_world_package(), identity, None)?;
        let staged = stage_native_world(saved, &slot, &graph)?;
        staged
            .reader
            .initialize_grid(slot.active_world(), identity)?;
        const BOTTOM: u32 = 0xc6fb_8b48;
        const TOP: u32 = 0x77c9_99b6;
        const HUMAN_ADULT: u32 = 0x120;
        const FLIGHTS: [(u64, u64); 2] = [
            (0xAE66_0050_4B91_0890, 0x8B09_0051_4BB8_3AB0),
            (0xAE66_0050_4B91_68C0, 0x8B09_0051_4BB8_3C80),
        ];
        for ((stair, sim), height) in FLIGHTS.into_iter().zip([3., 0.75]) {
            let slots = crate::saved_native_reader::rooms::built_slots(stair)?;
            assert_eq!(slots.len(), 4);
            let place = |name, exit| crate::slots::slot_position(stair, name, HUMAN_ADULT, exit);
            let (top, bottom) = (place(TOP, 0), place(BOTTOM, 1));
            assert!((top[1] - bottom[1] - height).abs() < 0.01);
            for (name, exit) in [(TOP, false), (BOTTOM, true)] {
                let answer = crate::saved_native_reader::slot_obstruction(
                    stair,
                    name,
                    false,
                    [4 << 32, 0],
                    sim,
                    HUMAN_ADULT,
                    exit,
                );
                assert_eq!(answer, 0, "{stair:016X} {name:08X}");
            }
        }
        // A Sim in view climbs a flight, any other is at once at its end. The
        // object moves by a whole clip when that clip ends.
        #[cfg(native_stubs)]
        for (stair, sim) in FLIGHTS {
            use crate::saved_native_reader::route_walk::{climb_saved_stair, View};
            let place = |name, exit| crate::slots::slot_position(stair, name, HUMAN_ADULT, exit);
            let up = [(BOTTOM, place(BOTTOM, 0)), (TOP, place(TOP, 1))];
            let down = [(TOP, place(TOP, 0)), (BOTTOM, place(BOTTOM, 1))];
            for (direction, ends) in [(1, up), (0, down)] {
                for view in [View::Always, View::Every(20), View::Never] {
                    let climb = climb_saved_stair(stair, sim, direction, ends, view);
                    eprintln!("CLIMB {stair:016X} {direction} {view:?} {climb:?}");
                    // Only the view at the start decides how the flight is passed.
                    let seen = view != View::Never;
                    assert_eq!(climb.result, if seen { 0 } else { 2 });
                    assert_eq!(climb.frames > 0, seen);
                    assert!(climb.from_goal < 0.05 && climb.longest_step < 0.7);
                }
            }
        }
        assert!(staged.reader.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// A script counts the lanes of a platform or a pool by its routing
    /// slots. Without a lane it ends the route of a Sim who stands beside it.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn saved_platforms_and_pools_have_a_lane_for_each_portal() -> Result<()> {
        use crate::saved_native_reader::{placement::is_on_platform, rooms::lanes};
        let (staged, _mount) = mount_p01()?;
        let mut faults = Vec::new();
        let mut kinds = std::collections::BTreeMap::<_, [usize; 3]>::new();
        for owner in lanes::owners() {
            let guid = owner.guid;
            let slots = crate::saved_native_reader::rooms::built_slots(guid)?;
            let kind = owner.kind;
            let row = kinds
                .entry((kind.unwrap_or("other"), owner.table.is_some()))
                .or_default();
            row[0] += 1;
            row[1] += owner.portals.len();
            row[2] += slots.len();
            if slots.is_empty() && owner.table.unwrap_or_default() == 0 {
                faults.push(format!("{guid:016X} {kind:?} {:?} has none", owner.catalog));
            }
            let Some(kind) = kind else {
                continue;
            };
            let run = if kind == "Platform" { 0.4 } else { 0.975 };
            if slots.len() != owner.portals.len() * 2 {
                faults.push(format!("{guid:016X} {kind} {} slots", slots.len()));
                continue;
            }
            for (lane, portal) in owner.portals.iter().enumerate() {
                let [[a, b], [c, d]] = [portal[0].0, portal[1].0];
                if ((a - c).hypot(b - d) - run).abs() > 0.01 {
                    faults.push(format!("{guid:016X} {kind} {lane} {portal:?}"));
                }
                for (side, exit, (xz, _)) in
                    [("Outside", false, portal[0]), ("Inside", true, portal[1])]
                {
                    let at = lanes::position(guid, lanes::slot(kind, side, lane), exit);
                    let away = (at[0] - xz[0]).hypot(at[2] - xz[1]);
                    let raised = is_on_platform(at) != 0;
                    if away > 0.01 || (kind == "Platform" && raised != exit) {
                        faults.push(format!("{guid:016X} {kind} {side}{lane} {at:?} {xz:?}"));
                    }
                }
            }
        }
        println!("LANES (kind, table) [objects, portals, slots] {kinds:?}");
        assert!(faults.is_empty(), "{} {faults:#?}", faults.len());
        assert!(staged.reader.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// Prints the lanes a script may use at each platform on the paths of
    /// the plans in `OPENHOOD_REPLAY` (see `replays_traced_plans`).
    /// A row starts with `label:GUID of the Sim:count`.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_REPLAY"]
    fn traced_plans_find_a_lane_at_their_platforms() -> Result<()> {
        use crate::{
            route_search::planner::job::PlanPoint,
            saved_native_reader::{
                rooms::lanes,
                route_replay::{replay, TracedPlan},
            },
        };
        let mount = mount_p01()?;
        let list = std::fs::read_to_string(std::env::var("OPENHOOD_REPLAY")?)?;
        let rows: Vec<Vec<&str>> = list.lines().map(|l| l.split(' ').collect()).collect();
        let mut plans = Vec::new();
        for row in &rows {
            let point = |i: usize| -> Result<PlanPoint> {
                Ok(PlanPoint {
                    x: row[i].parse()?,
                    z: row[i + 1].parse()?,
                    level: row[i + 2].parse()?,
                })
            };
            plans.push(TracedPlan {
                start: point(3)?,
                goal: point(6)?,
                flags: u32::from_str_radix(row[10], 16)?,
                mode: row[11].parse()?,
            });
        }
        let mut paths = Vec::new();
        replay(&plans, |_, done| paths.push((done.status, done.nodes)));
        let platforms: Vec<_> = lanes::owners()
            .into_iter()
            .filter(|owner| owner.kind == Some("Platform"))
            .map(|owner| owner.guid)
            .collect();
        for (row, (status, nodes)) in rows.iter().zip(paths) {
            println!("LANE {} {status:?} nodes={}", row[0], nodes.len());
            let mut found = None;
            for (index, (at, level, owner)) in nodes.iter().enumerate() {
                if *owner == 0 {
                    continue;
                }
                let from = nodes[index.saturating_sub(1)].0;
                if !platforms.contains(owner) {
                    continue;
                }
                let start = std::time::Instant::now();
                let free = lanes::platform_lanes(*owner, from, *at);
                let time = start.elapsed();
                let sim = row[0].split(':').nth(1).context("missing Sim")?;
                let sim = u64::from_str_radix(sim, 16)?;
                let clear = lanes::clear_lanes(*owner, from, &free, sim);
                println!("  {index} {owner:016X} {at:?} level={level} {time:?} lanes={free:?} clear={clear:?}");
                found = Some(found.unwrap_or(false) || !clear.is_empty());
            }
            assert_ne!(found, Some(false), "{}", row[0]);
        }
        let unsupported = mount.0.reader.unsupported_calls()?;
        anyhow::ensure!(unsupported.is_empty(), "{unsupported:?}");
        Ok(())
    }

    /// The scripts of the scout-o session failed to step aside of the door
    /// that stopped a Sim: they limit the goals to the door's `RoomId`, and
    /// then try once more without rooms.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn a_stopped_sim_steps_aside_in_the_room_of_the_door() -> Result<()> {
        use crate::saved_native_reader::route_goal_replay::{placed, plan, Ask};
        let _mount = mount_p01()?;
        for (follower, door) in [
            (0x8B09_0051_4BB8_3C10, 0x880F_00E0_8440_6780),
            (0x8B09_0051_4BB8_38D0, 0xAE66_0050_4B90_EF30),
            (0x8B09_0051_4BB8_38D0, 0xAE66_0050_4B90_F7C0),
        ] {
            let (center, (lot, _, room)) = placed(door).context("missing door")?;
            for (target, radii, rooms) in
                [(door, [1.0, 3.0], vec![room]), (0, [1.0, -1.0], Vec::new())]
            {
                let status = plan(&Ask {
                    follower,
                    target,
                    center,
                    radii,
                    lot,
                    rooms,
                });
                assert_eq!(status, 1, "{follower:016X} beside {door:016X}");
            }
        }
        Ok(())
    }

    /// Every slot of the save, and a ring around every object, is a goal that
    /// a script may give. A plan may find no route, but must have an answer. A
    /// whole town takes 25 minutes without optimization.
    #[test]
    #[ignore = "requires a save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn a_plan_to_every_saved_object_has_an_answer() -> Result<()> {
        let _mount = mount_p01()?;
        let (statuses, refused) = crate::saved_native_reader::route_goal_replay::sweep();
        println!("SWEEP statuses={statuses:?} refused={refused}");
        assert!(statuses[&1] > 100, "{statuses:?}");
        assert_eq!(refused, 0);
        Ok(())
    }

    /// The Sims of the save walk their routes in the body for a Sim in view.
    /// It needs a Sim's own model box, not the one of its catalog entry.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE, OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
    fn saved_sims_in_view_walk_their_routes_in_the_animated_body() -> Result<()> {
        use crate::saved_native_reader::route_walk::{walk_saved_routes, View};
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        crate::resources::oh_xml_enable(Some(no_xml));
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        // The long frame is one of a session at triple speed.
        let mut lengths = Vec::new();
        for (view, frame) in [
            (View::Never, 1. / 30.),
            (View::Always, 1. / 30.),
            (View::Always, 1. / 3.),
            (View::Every(45), 1. / 30.),
        ] {
            let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
            let identity = crate::world_name::for_save(&slot).ok();
            let _mount = save_resource_scope::mount_saved_world(
                slot.active_world_package(),
                identity,
                None,
            )?;
            let staged = stage_native_world(saved, &slot, &graph)?;
            staged
                .reader
                .initialize_grid(slot.active_world(), identity)?;
            let walks = walk_saved_routes(view, frame, 120.);
            for walk in &walks {
                let sim = walk.follower;
                eprintln!("WALK view={view:?} frame={frame} sim={sim:016X} {walk:?}");
            }
            eprintln!("WALK unsupported {:?}", staged.reader.unsupported_calls()?);
            let expected: &[&str] = match view {
                View::Never => &["Simple"],
                View::Always => &["Animated"],
                View::Every(_) => &["Animated", "Simple"],
            };
            assert!(walks.iter().any(|walk| walk.started));
            for walk in walks.iter().filter(|walk| walk.started) {
                // The body is noted before the camera turns, so the frame of the
                // first turn still shows the old one.
                let short =
                    matches!(view, View::Every(45)) && walk.bodies.values().sum::<usize>() <= 46;
                assert!(short || walk.bodies.keys().eq(expected), "{walk:?}");
            }
            // A point is never on a slope; the box of a Sim is.
            assert!(walks.iter().any(|walk| walk.on_hill > 0));
            assert!(staged.reader.unsupported_calls()?.is_empty());
            // The first route of a Sim begins at the same place in every pass.
            let mut met = std::collections::BTreeSet::new();
            lengths.push(
                walks
                    .iter()
                    .filter(|walk| met.insert(walk.follower) && walk.started)
                    .map(|walk| (walk.follower, walk.walked, walk.arrived))
                    .collect::<Vec<_>>(),
            );
        }
        // A long frame and a camera that turns away change neither the pace
        // nor the end of a walk.
        let [_, short, others @ ..] = lengths.as_slice() else {
            unreachable!()
        };
        for other in others {
            for (&(sim, walked, end), &(same, again, end_again)) in short.iter().zip(other) {
                assert_eq!(sim, same);
                assert!(
                    (walked - again).abs() < walked * 0.02 + 0.1,
                    "{sim:X} {walked} {again}"
                );
                assert_eq!(end.is_some(), end_again.is_some());
            }
        }
        Ok(())
    }

    /// The shore search asks no script about a door and counts no lock, also
    /// on a lot whose scripts want to be asked.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn a_shore_search_asks_no_script_about_a_door() -> Result<()> {
        use crate::saved_native_reader::{set_object_position, shore_places};
        let _mount = mount_p01()?;
        let walker = 0x8B09_0051_4BB8_4020;
        set_object_position(walker, [1442.3689, 12.934647, 1720.8027]);
        let search = |(sim, water)| shore_places::places_on_shore(sim, water);
        let cases = [
            (walker, [1445.3689, 12.934647, 1723.8027]),
            // All 31 refusals of the scout-q session.
            (0x880F_00E0_8440_75D0, [982.839, 10.6539955, 1701.1073]),
        ];
        let quiet = cases.map(search);
        assert!(quiet.iter().flatten().any(|places| !places.is_empty()));
        shore_places::ask_scripts_everywhere();
        let asking = cases.map(search);
        assert!(asking.iter().all(Option::is_some));
        assert_eq!(asking, quiet);
        Ok(())
    }

    /// The way back from an off-screen place on a road leads through the doors
    /// of a lot whose scripts want to be asked about them. A script that opens
    /// every door leaves the answer as it is without questions. No point is
    /// known in this save where the doors are asked about and a place is found:
    /// `a_door_that_the_script_locks_ends_the_only_plan` covers what an answer
    /// changes.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn a_way_back_from_the_road_asks_about_the_doors() -> Result<()> {
        use crate::saved_native_reader::{offscreen_road, shore_places};
        let _mount = mount_p01()?;
        // A Sim stands here, in a house with doors to the street.
        let at = [1022.23553, 11.035907, 1555.9294];
        let (quiet, asked) = offscreen_road::lane_place(at, 60.0, 2);
        assert!(quiet.is_some() && asked.is_empty());
        // The plans from here find a place and meet no door.
        let open = [998.23553, 11.035907, 1531.9294];
        let place = offscreen_road::lane_place(open, 60.0, 2);
        assert!(matches!(place, (Some(Some(_)), _)));
        shore_places::ask_scripts_everywhere();
        // The outer `None` is a refused search, the inner one finds no place.
        let (found, asked) = offscreen_road::lane_place(at, 60.0, 2);
        assert_eq!(found.context("refused")?, quiet.context("refused")?);
        assert!(!asked.is_empty());
        assert_eq!(offscreen_road::lane_place(open, 60.0, 2), place);
        Ok(())
    }

    /// The `World_CanSeeObjectImpl` call of the live run near tick 66357: a
    /// Sim on the ground floor looks up at one on the floor above. The line
    /// leaves by a window, meets the wall upstairs above the three tiles wide
    /// ground floor window `880F00E084406F50`, goes through and comes out
    /// inside the other Sim's capsule, which nothing meets.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn a_ground_floor_window_is_not_listed_on_the_floor_above() -> Result<()> {
        let (staged, _mount) = mount_p01()?;
        let target = 0x8B09_0051_4BB8_3D00;
        crate::saved_native_reader::set_object_position(target, [1550.2003, 13.729625, 1463.9287]);
        let eye = [1552.8196, 12.6707115, 1466.2927];
        let unseen = crate::saved_native_reader::can_see_object(eye, target, true);
        assert_eq!(unseen, 0);
        let unsupported = staged.reader.unsupported_calls()?;
        assert_eq!(unsupported.get("World_CanSeeObjectImpl"), None);
        Ok(())
    }

    /// Every line of the sweep has an answer.
    fn check_openings(tally: &crate::saved_native_reader::route_candidates::sweep::Tally) {
        eprintln!("{tally:#X?}");
        assert!(tally.unboxed.is_empty());
        // TS3W tests a diagonal wall away from the hit, so a thin window
        // without a body stays closed there; a half wall ends below the
        // middle of a window.
        let straight = ["saved", "ground", "upper", "basement", "foundation"];
        for (kind, [open, closed]) in &tally.windows {
            assert!(!straight.contains(kind) || *open > 9 * closed, "{kind}");
        }
        assert!(tally.refused.is_empty());
    }

    /// A saved window keeps its angle in its component. Turned a quarter in
    /// place it stands across its wall, and the wall ends the lines that went
    /// through it.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn a_saved_window_turned_in_place_no_longer_opens_its_wall() -> Result<()> {
        let _mount = mount_p01()?;
        let turned = crate::saved_native_reader::route_candidates::sweep::turned_windows(20);
        assert_eq!(turned.len(), 20);
        for (window, free) in turned {
            assert_eq!(free, Ok(false), "{window:016X}");
        }
        Ok(())
    }

    /// Run this and the next sweep after every change to sight lines, walls or
    /// openings: like all tests on the save they are in no shared run.
    /// `cargo test -p oh-scriptcore --lib answers_the_lines_past_it -- --ignored
    /// --nocapture --test-threads=1` prints the counts. Slow without
    /// optimization: set `CARGO_PROFILE_TEST_OPT_LEVEL=2`.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn every_saved_opening_answers_the_lines_past_it() -> Result<()> {
        let _mount = mount_p01()?;
        let tally = crate::saved_native_reader::route_candidates::sweep::saved_openings();
        check_openings(&tally);
        assert_eq!(tally.openings["saved"], 1917);
        Ok(())
    }

    /// The same for the windows and doors on sale, in every kind of wall
    /// the save has.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn every_opening_on_sale_answers_the_lines_past_it() -> Result<()> {
        let _mount = mount_p01()?;
        let tally = crate::saved_native_reader::route_candidates::sweep::catalog_openings();
        check_openings(&tally);
        assert_eq!(tally.openings.len(), 10);
        Ok(())
    }

    /// The `walk-ad` stop at tick 7247: a Sim looks at another one through
    /// a wall one metre beside a window. The window box does not cover the
    /// hit, so the wall ends the line.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn a_wall_beside_a_window_hides_the_sim_behind_it() -> Result<()> {
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        crate::resources::oh_xml_enable(Some(no_xml));
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let identity = crate::world_name::for_save(&slot).ok();
        let _mount =
            save_resource_scope::mount_saved_world(slot.active_world_package(), identity, None)?;
        let staged = stage_native_world(saved, &slot, &graph)?;
        staged
            .reader
            .initialize_grid(slot.active_world(), identity)?;
        let target = 0x8B09_0051_4BB8_4020;
        crate::saved_native_reader::set_object_position(target, [1472.4323, 10.985173, 1515.8339]);
        let eye = [1473.785, 12.676636, 1518.1128];
        assert_eq!(
            crate::saved_native_reader::can_see_object(eye, target, true),
            0
        );
        let unsupported = staged.reader.unsupported_calls()?;
        assert_eq!(unsupported.get("World_CanSeeObjectImpl"), None);
        // The `walk-ag` line meets the same wall by its corner, where the
        // wall it borders is a little nearer than the one along the corner.
        let walker = 0x8B09_0051_4BB8_3B00;
        crate::saved_native_reader::set_object_position(walker, [1473.789, 10.985588, 1518.1079]);
        let eye = [1472.7656, 12.676253, 1516.837];
        assert_eq!(
            crate::saved_native_reader::sight_answer(eye, walker, true),
            Ok(false)
        );
        // The scout-e line at tick 59121 meets the end of that wall at
        // the corner, where it is as near as the wall along the corner.
        // Neither has a window over the hit. The Sims that stood in the
        // way in the save had walked off by then.
        for (sim, at) in [
            (target, [1596.257, 10.972626, 1467.7668]),
            (0x8B09_0051_4BB8_3B20, [1410.4163, 10.96344, 1610.7463]),
            (0x8B09_0051_4BB8_3AE0, [1471.1, 10.982161, 1515.1573]),
        ] {
            crate::saved_native_reader::set_object_position(sim, at);
        }
        let eye = [1471.0986, 12.673208, 1515.1512];
        assert_eq!(
            crate::saved_native_reader::sight_answer(eye, walker, true),
            Ok(false)
        );
        // Through the opening of that window the line first meets the
        // window's body. The eye moved past it lies inside the wall, which
        // the index then does not meet, and the target is in sight.
        crate::saved_native_reader::set_object_position(target, [1474.665, 10.985173, 1516.25]);
        let eye = [1475.1061, 12.688, 1517.8026];
        assert_eq!(
            crate::saved_native_reader::sight_answer(eye, target, true),
            Ok(true)
        );
        // The `walk-ah` Sim looks down from inside the wall of a window on
        // another house. The index does not meet that wall.
        let sim = 0x8B09_0051_4BB8_3D20;
        crate::saved_native_reader::set_object_position(sim, [1210.0728, 11.792489, 1576.096]);
        let eye = [1210.079, 13.483537, 1576.0968];
        assert_eq!(
            crate::saved_native_reader::sight_answer(eye, sim, true),
            Ok(false)
        );
        assert_eq!(
            crate::saved_native_reader::can_see_object(eye, sim, true),
            0
        );
        // The scout-q stop at tick 12302: a walking Sim looks down at himself
        // from inside a wall, with a run of 2.4e-6 along it. That is more
        // than none, so the index does not meet the wall.
        crate::saved_native_reader::set_object_position(target, [1503.1748, 11.729401, 1638.6322]);
        let eye = [1503.1713, 13.420448, 1638.6375];
        assert_eq!(
            crate::saved_native_reader::sight_answer(eye, target, true),
            Ok(false)
        );
        let unsupported = staged.reader.unsupported_calls()?;
        assert_eq!(unsupported.get("World_CanSeeObjectImpl"), None);
        Ok(())
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save"]
    fn bookshelf_saved_books_have_no_slot_table() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let classes: Vec<_> = graph.classes().collect();
        let package = slot.active_world();
        let saved = saved_world_objects::parse(package, &graph)?;
        for guid in (0x880f_00e0_843f_a910..=0x880f_00e0_843f_a9a0).step_by(16) {
            let object = saved
                .objects
                .iter()
                .find(|object| object.guid == guid)
                .context("missing saved bookshelf content")?;
            let (class, _) = graph
                .typed_record(object.script.context("missing book script")?.managed_record as usize)
                .context("missing book record")?;
            assert_eq!(
                classes[class].plain_name(),
                Some("Sims3.Gameplay.Objects.BookGeneral")
            );
            assert_eq!(object.slots, None);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save and installed slot resources"]
    fn restores_bookshelf_containment_and_saved_slot_matrices() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let classes: Vec<_> = graph.classes().collect();
        let package = slot.active_world();
        let saved = saved_world_objects::parse(package, &graph)?;
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing game dir")?;
        let game =
            oh_vfs::GameInstall::discover_with_user_content(std::path::Path::new(&root), None)?;
        let vfs = oh_vfs::Vfs::new(game.sources().to_vec())?;
        let load = |key: Tgi| -> Result<_> {
            if let Some(entry) = package.entries().iter().find(|entry| entry.tgi == key) {
                return Ok(package.read(entry)?);
            }
            vfs.read(&vfs.get(&key).context("missing slot resource")?)
        };
        let shelves = saved.objects.iter().filter_map(|object| {
            let (class, _) = graph.typed_record(object.script?.managed_record as usize)?;
            classes[class]
                .plain_name()?
                .ends_with(".BookshelfTallLibrary")
                .then_some(object)
        });
        let mut shelf_guids = std::collections::HashSet::new();
        for shelf in shelves {
            let key = shelf.slots.context("missing bookshelf slot resource key")?;
            let names = lot::parse_containment_slot_names(&load(key)?)?;
            assert!(
                names.is_empty(),
                "unexpected BookshelfTallLibrary containment"
            );
            shelf_guids.insert(shelf.guid);
        }
        assert!(
            !shelf_guids.is_empty(),
            "missing BookshelfTallLibrary placements"
        );
        assert!(!saved
            .objects
            .iter()
            .filter_map(|object| object.transform.as_ref()?.parent.as_ref())
            .any(|parent| shelf_guids.contains(&parent.object_id) && parent.flags[1] != 0));
        let matrices = saved_static_slots(
            &saved.objects,
            &HashMap::new(),
            |key| {
                load(key)
                    .ok()
                    .and_then(|bytes| lot::parse_slot_table(&bytes).ok())
            },
            |_, _| None,
        );
        let objects: HashMap<_, _> = saved
            .objects
            .iter()
            .map(|object| (object.guid, object))
            .collect();
        let mut by_resource = HashMap::new();
        let mut containment_matrices = 0;
        for &((parent, name, bone), matrix) in &matrices {
            if bone {
                continue;
            }
            let key = objects[&parent].slots.context("missing parent slot key")?;
            let table = by_resource
                .entry(key)
                .or_insert_with(|| {
                    load(key)
                        .ok()
                        .and_then(|bytes| lot::parse_slot_table(&bytes).ok())
                })
                .as_ref()
                .context("missing parent slot table")?;
            if table.routing.iter().any(|row| row.name_hash == name) {
                continue;
            }
            let row = table
                .containment
                .iter()
                .find(|row| row.name_hash == name)
                .context("missing containment placement slot")?;
            assert_eq!(row.matrix, matrix);
            containment_matrices += 1;
        }
        assert!(
            containment_matrices > 0,
            "missing saved containment placements"
        );
        eprintln!(
            "Bookshelf placements: {}, total static matrices: {}, containment matrices: {containment_matrices}",
            shelf_guids.len(), matrices.len()
        );
        Ok(())
    }

    /// `Lot.EnsureLotObjects` creates what a lot of its type lacks and destroys
    /// what it has too many of. With the lot types of the save it does neither.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
    fn every_lot_has_the_objects_of_its_type() -> Result<()> {
        use crate::saved_native_reader::component_queries::{lot_kind, LotKindQuery};
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        crate::resources::oh_xml_enable(Some(no_xml));
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let classes: Vec<_> = graph.classes().collect();
        let mut boxes: HashMap<u64, [usize; 3]> =
            saved.lot_added.iter().map(|&lot| (lot, [0; 3])).collect();
        for object in &saved.objects {
            let Some(script) = object.script else {
                continue;
            };
            let (class, _) = graph
                .typed_record(script.managed_record as usize)
                .context("missing script record")?;
            let name = classes[class].plain_name().unwrap_or_default();
            let kind = match name.rsplit('.').next().unwrap_or_default() {
                "Mailbox" | "MailboxWall" => 0,
                "TrashcanOutside" => 1,
                "PostBoxJobBoard"
                | "TrashcanIndoorModernHouseboat"
                | "Helm"
                | "ResortFrontDesk"
                | "SeasonalLotMarker" => 2,
                _ => continue,
            };
            boxes
                .get_mut(&object.group_id)
                .context("a box outside every lot")?[kind] += 1;
        }
        let identity = crate::world_name::for_save(&slot).ok();
        let _mount =
            save_resource_scope::mount_saved_world(slot.active_world_package(), identity, None)?;
        let staged = stage_native_world(saved, &slot, &graph)?;
        let mut lots = [0; 2];
        for (lot, found) in boxes {
            let class = lot_kind(lot, LotKindQuery::Class) as usize;
            let wanted = [[1, 1, 0], [0; 3]]
                .get(class)
                .with_context(|| format!("lot {lot:016X} has type {class}"))?;
            assert_eq!(&found, wanted, "lot {lot:016X} of type {class}");
            lots[class] += 1;
        }
        assert_eq!(lots, [46, 38]);
        let unsupported = staged.reader.unsupported_calls()?;
        assert_eq!(unsupported.get("World_GetLotType"), None);
        Ok(())
    }

    /// The save keeps two objects on rig bones of their owners.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save and installed slot resources"]
    fn saved_bone_links_have_a_static_frame() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let frames: HashMap<_, _> = saved_static_slots(
            &saved.objects,
            &HashMap::new(),
            |key| {
                crate::slots::find_slot_resource(key, |bytes| Ok(lot::parse_slot_table(bytes)?))
                    .ok()?
            },
            saved_resting_bone,
        )
        .into_iter()
        .collect();
        let links = saved.objects.iter().filter_map(|object| {
            let parent = object.transform.as_ref()?.parent.as_ref()?;
            (parent.flags[1] != 0).then_some((object, parent))
        });
        let mut count = 0;
        for (object, parent) in links {
            let frame = frames.get(&(parent.object_id, parent.slot_hash, true));
            eprintln!(
                "{:016X} on {:016X}: effect {}, script {}, {frame:?}",
                object.guid,
                parent.object_id,
                object.effect,
                object.script.is_some()
            );
            assert!(frame.is_some(), "{:016X}", object.guid);
            // The holder's rig has the bone, so the object follows it on screen.
            let holder = saved.objects.iter().find(|o| o.guid == parent.object_id);
            let rig = holder.and_then(|holder| holder.animation_rig);
            let bone = rig.and_then(|rig| saved_resting_bone(rig, parent.slot_hash));
            assert!(bone.is_some(), "{:016X}", object.guid);
            count += 1;
        }
        assert_eq!(count, 2);
        Ok(())
    }

    /// The staging path of the boot: Sim outfits are read before the world is mounted.
    #[test]
    #[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE"]
    fn staged_sims_find_their_outfits_before_the_mount() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        assert!(save_resource_scope::active_package()?.is_none());
        let sims = crate::sim_models::saved_sims(
            slot.active_world(),
            saved
                .objects
                .iter()
                .filter(|object| object.sim_component)
                .map(|object| (object.guid, object.sim_outfit)),
        );
        assert_eq!(sims.len(), 54);
        for sim in &sims {
            let bytes = sim
                .bytes
                .as_deref()
                .with_context(|| format!("{:016X}", sim.guid))?;
            oh_formats::sim_presets::parse_simo(bytes)?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save, installed slot resources, and boot scratch"]
    fn city_hall_routing_slots_are_available() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let package = slot.active_world();
        let saved = saved_world_objects::parse(package, &graph)?;
        let city_hall = saved
            .objects
            .iter()
            .find(|obj| obj.guid == 0x2a9e_0050_b9d0_a980)
            .context("missing City Hall object")?;
        let key = city_hall.slots.context("missing City Hall slot key")?;
        let _scope =
            save_resource_scope::mount_saved_world(slot.active_world_package(), None, None)?;
        let slots =
            crate::slots::read_slot_resource(key, |bytes| Ok(lot::parse_routing_slots(bytes)?))?;
        assert_eq!(
            key,
            Tgi {
                type_id: lot::RSLT_TYPE,
                group: 0,
                instance: 0xfb8c_35d4_1305_6e11
            }
        );
        assert_eq!(slots.len(), 5);
        let group = saved
            .groups
            .iter()
            .find(|group| group.key.instance == city_hall.group_id)
            .context("missing City Hall group")?;
        let lot_key = slot
            .active_lot_key(city_hall.group_id)
            .context("missing City Hall lot key")?;
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == lot_key)
            .context("missing City Hall lot description")?;
        let description = package.read(entry)?;
        let lot = lot::parse_description(&description)?;
        let transform = city_hall
            .transform
            .as_ref()
            .context("missing City Hall transform")?;
        assert!(transform.parent.is_none());
        let owner = NativeObjectState {
            guid: city_hall.guid,
            group: city_hall.group_id,
            group_origin: group.origin,
            group_heading: group.heading,
            destination_frame: Some(NativeGroupFrame {
                origin: lot.origin,
                heading: lot.heading,
            }),
            spatial: city_hall.spatial,
            lighting_dimmer: city_hall.lighting_dimmer,
            sacs: city_hall.sacs,
            audio: city_hall.audio,
            catalog: city_hall.catalog,
            preset: city_hall.preset,
            visual: city_hall.visual,
            slot_resource: Some(key),
            managed_record: None,
            transform: Some(NativeTransform {
                position: transform.position,
                rotation: transform.rotation,
                parent: None,
            }),
            location: city_hall.location,
        };
        let reader = SavedNativeReader::mount(
            NativeObjects::from_saved([owner])?,
            [],
            Vec::new(),
            0,
            Vec::new(),
            HashMap::new(),
            None,
        )?;
        let name = 0x484b_cc3d;
        assert_eq!(slots[0].name_hash, name);
        let position = crate::slots::slot_position(city_hall.guid, name, 0, 0);
        for (actual, expected) in position.into_iter().zip([1300.4619, 13.284992, 1565.9326]) {
            assert!((actual - expected).abs() < 0.001, "position {position:?}");
        }
        let buffer = crate::slots::slot_matrix(city_hall.guid, name);
        let values: [f32; 16] = std::array::from_fn(|index| {
            f32::from_le_bytes(buffer[index * 4..][..4].try_into().unwrap())
        });
        assert_eq!(values[12..15], position);
        assert!((values[8] + 0.9134873).abs() < 0.0001);
        assert_eq!(values[9], 0.0);
        assert!((values[10] - 0.4068672).abs() < 0.0001);
        assert_eq!(values[15], 1.0);
        assert!(reader.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save and installed audio packages"]
    fn pool_audio_component_and_deleted_event() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let pool = saved
            .objects
            .iter()
            .find(|obj| obj.guid == 0x41d2_0050_4eef_7010)
            .context("missing pool")?;
        assert_eq!(pool.group_id, 0xae66_0050_4969_0a90);
        assert!(pool.audio);
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing game dir")?;
        let game =
            oh_vfs::GameInstall::discover_with_user_content(std::path::Path::new(&root), None)?;
        let vfs = oh_vfs::Vfs::new(game.sources().to_vec())?;
        assert!(crate::resources::deleted_audio_stream(
            &vfs,
            "pool_water_loop"
        )?);
        Ok(())
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save"]
    fn saved_lot_window_location() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let window = saved
            .objects
            .iter()
            .find(|obj| obj.guid == 0x3bcf_0050_4b67_5870)
            .context("missing window")?;
        let location = window.location.context("missing window location")?;
        let transform = window
            .transform
            .as_ref()
            .context("missing window transform")?;
        let key = slot
            .active_lot_key(window.group_id)
            .context("missing window lot")?;
        let package = slot.active_world();
        let entry = package
            .entries()
            .iter()
            .find(|e| e.tgi == key)
            .context("missing window LDES")?;
        let bytes = package.read(entry)?;
        let desc = lot::parse_description(&bytes)?;
        let footprint = SavedLotFootprint {
            frame: NativeGroupFrame {
                origin: desc.origin,
                heading: desc.heading,
            },
            dimensions: desc.dimensions,
            level_range: desc.level_range,
        };
        let local = footprint.local_position(transform.position);
        assert_eq!(window.group_id, 0xae66_0050_4969_05e0);
        assert_eq!((location.flags, location.level), (0x82, 3));
        assert_eq!(local.map(f32::floor), [14., 29.]);
        let rooms = saved_room_bytes(package, window.group_id).context("missing room grid")?;
        assert_eq!(footprint.room(&rooms, local, location.level), Some(0));
        Ok(())
    }

    #[test]
    fn flat_floor_requires_one_matching_surface_and_complete_grid() {
        let lot = SavedLotFootprint {
            frame: NativeGroupFrame {
                origin: [0., 10., 0.],
                heading: 0.,
            },
            dimensions: [1, 1],
            level_range: [-1, 0],
        };
        let grid = |upper: [f32; 4]| {
            [1_u32, 2, 2, 2]
                .into_iter()
                .chain([1_f32; 4].into_iter().chain(upper).map(f32::to_bits))
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        let flat = grid([4.; 4]);
        assert_eq!(flat_floor_at(lot, &flat, [0.2, 0.4], 11.), Some(-1));
        assert_eq!(flat_floor_at(lot, &flat, [0.2, 0.4], 14.), Some(0));
        assert_eq!(flat_floor_at(lot, &flat, [0.2, 0.4], 12.), None);
        assert_eq!(flat_floor_at(lot, &flat, [1.0, 0.4], 14.), None);
        assert_eq!(
            flat_floor_at(lot, &flat[..flat.len() - 1], [0.2, 0.4], 11.),
            None
        );
        assert_eq!(flat_floor_at(lot, &grid([1.; 4]), [0.2, 0.4], 11.), None);
        assert_eq!(
            flat_floor_at(lot, &grid([0., 1., 2., 3.]), [0.2, 0.4], 11.),
            None
        );
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save"]
    fn city_hall_door_jig_positions_match_the_saved_floor_and_room() -> Result<()> {
        let slot = IndexedSaveSlot::open(Path::new(
            &std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save")?,
        ))?;
        let package = slot.active_world();
        let id = 0xae66_0050_4969_08d0;
        let read = |type_id, group| {
            let key = Tgi {
                type_id,
                group,
                instance: id,
            };
            let entry = package
                .entries()
                .iter()
                .find(|entry| entry.tgi == key)
                .context("missing lot resource")?;
            anyhow::Ok(package.read(entry)?)
        };
        let desc = read(types::LDES, 0)?;
        let desc = lot::parse_description(&desc)?;
        let lot = SavedLotFootprint {
            frame: NativeGroupFrame {
                origin: desc.origin,
                heading: desc.heading,
            },
            dimensions: desc.dimensions,
            level_range: desc.level_range,
        };
        let heights = read(0xb125_533a, 0x0093_d6d4)?;
        let rooms = saved_room_bytes(package, id).context("missing room grid")?;
        for (position, cell) in [
            ([1300.4619, 13.284992, 1565.9326], [31., 22.]),
            ([1299.3237, 13.284992, 1567.534], [32., 24.]),
        ] {
            let local = lot.local_position(position);
            assert_eq!(local.map(f32::floor), cell);
            assert_eq!(flat_floor_at(lot, &heights, local, position[1]), Some(0));
            assert_eq!(lot.room(&rooms, local, 0), Some(0));
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save"]
    fn saved_pickup_visual_state() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let saved = saved_world_objects::parse(slot.active_world(), &graph)?;
        let guid = 0x880f_00e0_8440_5650;
        let pickup = saved
            .objects
            .iter()
            .find(|obj| obj.guid == guid)
            .context("missing pickup")?;
        let children = saved
            .objects
            .iter()
            .filter(|obj| {
                obj.transform
                    .as_ref()
                    .and_then(|t| t.parent.as_ref())
                    .is_some_and(|p| p.object_id == guid)
            })
            .count();
        let catalog = pickup.catalog.context("missing truck catalog")?;
        assert_eq!(catalog.instance, 1398);
        assert_eq!(pickup.visual_state, Some((0, u32::MAX)));
        assert_eq!(children, 0);
        let parent = pickup
            .transform
            .as_ref()
            .and_then(|t| t.parent.as_ref())
            .context("missing saved truck attachment")?;
        assert_eq!(parent.object_id, 0x880f_00e0_8440_54f0);
        let bytes = crate::object_factory::saved_or_catalog(catalog)?
            .context("missing installed truck catalog")?;
        assert!(!oh_formats::objd::catalog_blocks_snow(&bytes)?);
        Ok(())
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save"]
    fn saved_platform_location() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let package = slot.active_world();
        let saved = saved_world_objects::parse(package, &graph)?;
        let guid = 0x41d2_0050_4eef_7030;
        let platform = saved
            .objects
            .iter()
            .find(|obj| obj.guid == guid)
            .context("missing platform")?;
        let lot_id = platform.group_id;
        assert_eq!(lot_id, 0xae66_0050_4969_0a90);
        let key = slot
            .active_lot_key(lot_id)
            .context("missing platform lot")?;
        let desc = package.read(
            package
                .entries()
                .iter()
                .find(|entry| entry.tgi == key)
                .context("missing lot descriptor")?,
        )?;
        let desc = lot::parse_description(&desc)?;
        let foot = SavedLotFootprint {
            frame: NativeGroupFrame {
                origin: desc.origin,
                heading: desc.heading,
            },
            dimensions: desc.dimensions,
            level_range: desc.level_range,
        };
        let location = platform.location.context("missing platform Location")?;
        let transform = platform
            .transform
            .as_ref()
            .context("missing platform Transform")?;
        let local = foot.local_position(transform.position);
        assert_eq!((location.flags, location.level), (0, 0));
        assert_eq!(local, [location.x, location.z]);
        assert_eq!(local.map(f32::floor), [30., 19.]);
        let rooms = saved_room_bytes(package, lot_id).context("missing room grid")?;
        assert_eq!(foot.room(&rooms, local, location.level), Some(0));
        let routing = SavedWorldRouting::open(&slot)?;
        assert!(!routing.contradicts_placement_level(lot_id, guid, 0));
        assert!(routing.contradicts_placement_level(lot_id, guid, 1));
        assert!(!routing.contradicts_placement_level(lot_id + 1, guid, 0));
        Ok(())
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save and installed world"]
    fn saved_lot_stair_location_agrees_with_saved_portals() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let package = slot.active_world();
        let saved = saved_world_objects::parse(package, &graph)?;
        let routing = SavedWorldRouting::open(&slot)?;
        for (guid, group, level, levels, lanes) in [
            (
                0x59e7_0050_90af_c0c0,
                0xae66_0050_4969_0a80,
                0,
                [0, 0],
                None,
            ),
            (
                0x3bcf_0050_d25f_dcb0,
                0xae66_0050_9944_4870,
                0,
                [1, 0],
                Some(5),
            ),
        ] {
            let stair = saved
                .objects
                .iter()
                .find(|obj| obj.guid == guid)
                .context("missing stairs")?;
            let location = stair.location.context("missing stair location")?;
            let transform = stair
                .transform
                .as_ref()
                .context("missing stair transform")?;
            assert_eq!(stair.group_id, group);
            assert_eq!((location.flags, location.level), (2, level));

            let key = slot
                .active_lot_key(stair.group_id)
                .context("missing stair lot")?;
            let entry = package
                .entries()
                .iter()
                .find(|entry| entry.tgi == key)
                .context("missing stair LDES")?;
            let description = package.read(entry)?;
            let desc = lot::parse_description(&description)?;
            let footprint = SavedLotFootprint {
                frame: NativeGroupFrame {
                    origin: desc.origin,
                    heading: desc.heading,
                },
                dimensions: desc.dimensions,
                level_range: desc.level_range,
            };
            let local = footprint.local_position(transform.position);
            assert_eq!(local, [location.x, location.z]);
            let grid = saved_room_bytes(package, stair.group_id).context("missing room grid")?;
            assert_eq!(footprint.room(&grid, local, location.level), Some(0));

            let placement = routing
                .modular_stair(group, guid)
                .context("missing modular stair")?;
            assert_eq!([placement.from.level, placement.to.level], levels);
            assert!(routing.is_stair(guid, Some(group), || panic!(
                "group already supplies the lot"
            )));
            assert!(routing.is_stair(guid, None, || Some(group)));
            assert!(!routing.is_stair(guid, Some(0), || Some(group)));
            assert!(!routing.is_stair(0, Some(group), || None));
            if let Some(n) = lanes {
                assert_eq!(routing.portals_for_owner(group, guid).count(), n);
            }
            assert!(saved_stair_level(&routing, guid, group, local, level));
            assert!(!saved_stair_level(&routing, guid, group, local, level + 1));
            assert!(!saved_stair_level(
                &routing,
                guid,
                group,
                [local[0] + 0.25, local[1]],
                level
            ));
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the P01 Aurora Skies save"]
    fn saved_insect_spawner_location() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?;
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = save_objects::parse(&bytes)?;
        let package = slot.active_world();
        let saved = saved_world_objects::parse(package, &graph)?;
        let spawner = saved
            .objects
            .iter()
            .find(|obj| obj.guid == 0xae66_0051_60c5_4680)
            .context("missing insect spawner")?;
        let location = spawner.location.context("missing spawner location")?;
        assert_eq!(location.flags, 2);
        assert_eq!([location.x, location.z], [0.0, 0.0]);
        assert_eq!(location.level, i32::MAX);
        let transform = spawner
            .transform
            .as_ref()
            .context("missing spawner transform")?;
        assert!(transform.parent.is_none());
        assert!(slot.active_lot_key(spawner.group_id).is_none());
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::LDES)
        {
            let bytes = package.read(entry)?;
            let description = lot::parse_description(&bytes)?;
            let footprint = SavedLotFootprint {
                frame: NativeGroupFrame {
                    origin: description.origin,
                    heading: description.heading,
                },
                dimensions: description.dimensions,
                level_range: description.level_range,
            };
            let [x, z] = footprint.local_position(transform.position);
            let [width, depth] = footprint.dimensions.map(|size| size as f32);
            assert!(!(0.0..=width).contains(&x) || !(0.0..=depth).contains(&z));
        }
        Ok(())
    }

    #[test]
    fn saved_locations_resolve_loaded_flags_and_inherit_the_root_room() -> Result<()> {
        let lot_id = 42;
        let group = 90;
        let frame = NativeGroupFrame::default();
        let lot = SavedLotFootprint {
            frame,
            dimensions: [2, 2],
            level_range: [-1, 0],
        };
        let mut bytes = Vec::new();
        for field in [1_u32, 2, 2, 2] {
            bytes.extend(field.to_le_bytes());
        }
        for room in 0_i16..32 {
            bytes.extend(room.to_le_bytes());
        }
        // Each room definition numbers the rooms on its own; a Location takes
        // the rooms of definition 2.
        let mut other = bytes[..16].to_vec();
        other.extend([99_i16; 32].into_iter().flat_map(i16::to_le_bytes));
        let mut writer = PackageWriter::new();
        for definition in [0, 1, 3] {
            writer.add(
                lot::rooms::definition_key(lot_id, definition),
                &other,
                false,
            )?;
        }
        writer.add(lot::rooms::definition_key(lot_id, 2), &bytes, false)?;
        let package = Package::from_bytes(writer.finish()?)?;
        let states = [(1, 0, 0), (2, 2, 0), (3, 0, i32::MAX)].map(|(guid, flags, level)| {
            NativeObjectState {
                guid,
                group,
                group_origin: frame.origin,
                group_heading: frame.heading,
                destination_frame: Some(frame),
                spatial: NativeSpatialComponents {
                    sim: true,
                    ..NativeSpatialComponents::default()
                },
                sacs: false,
                audio: false,
                lighting_dimmer: None,
                catalog: None,
                preset: None,
                visual: None,
                slot_resource: None,
                managed_record: None,
                transform: Some(NativeTransform {
                    position: [1.75, 0.0, 0.25],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    parent: None,
                }),
                location: Some(NativeLocation {
                    flags,
                    x: 1.75,
                    z: 0.25,
                    level,
                }),
            }
        });
        let mut attached = states[0].clone();
        attached.guid = 4;
        attached.transform.as_mut().unwrap().parent = Some(NativeParent {
            guid: 1,
            slot_hash: 7,
            flags: [1, 0],
        });
        attached.location = Some(NativeLocation {
            flags: 0,
            x: 0.25,
            z: 0.75,
            level: -1,
        });
        let mut ordinary = states[1].clone();
        ordinary.guid = 5;
        ordinary.group = lot_id;
        ordinary.spatial.sim = false;
        let mut mismatched = ordinary.clone();
        mismatched.guid = 6;
        mismatched.location.as_mut().unwrap().z = 0.75;
        let mut unconfirmed = ordinary.clone();
        unconfirmed.guid = 7;
        // A restored placement keeps its transform; the independent bit 2 is ignored.
        let mut flagged = ordinary.clone();
        flagged.guid = 8;
        flagged.location = Some(NativeLocation {
            flags: 0x86,
            x: 0.75,
            z: 0.75,
            level: 0,
        });
        // A household boat docked on the lot keeps its own group and takes
        // the lot from its root. An unattached object of a group that is no lot
        // takes the lot under it.
        let mut docked = attached.clone();
        docked.guid = 9;
        docked.group = 777;
        docked
            .transform
            .as_mut()
            .unwrap()
            .parent
            .as_mut()
            .unwrap()
            .guid = 5;
        let mut foreign = ordinary.clone();
        foreign.guid = 10;
        foreign.group = 777;
        // A book from an inventory that a Sim put down on the lot: the global
        // manager still holds it.
        let mut book = states[0].clone();
        book.guid = 11;
        book.spatial.sim = false;
        // The running flags of a live session say nothing about the place.
        let mut running = states[0].clone();
        running.guid = 12;
        running.location.as_mut().unwrap().flags = 0x419;
        let mut registered = flagged.clone();
        registered.guid = 13;
        registered.location.as_mut().unwrap().flags = 0x99;
        // The saved point and the Transform lie on two sides of a cell edge.
        let mut edge = states[0].clone();
        edge.guid = 14;
        edge.transform.as_mut().unwrap().position[0] = 1.001;
        edge.location.as_mut().unwrap().x = 0.999;
        let edge_rooms = [0.999, 1.001].map(|x| lot.room(&bytes, [x, 0.25], 0));
        assert_ne!(edge_rooms[0], edge_rooms[1]);
        // Bit 0x800 is a floor cutout that is switched off, 0x20 a roof: only
        // the latter says something about the place.
        let [cutout, unkept, roof] = [(15, 0x882), (16, 0x806), (17, 0xa2)].map(|(guid, flags)| {
            let mut object = ordinary.clone();
            object.guid = guid;
            object.location.as_mut().unwrap().flags = flags;
            object
        });
        // On the far edge of the lot, which its room grid does not hold.
        let mut border = running.clone();
        border.guid = 22;
        border.transform.as_mut().unwrap().position[0] = 2.0;
        border.location.as_mut().unwrap().x = 2.0;
        // A lamp of a group that is no lot, on the street and on a lot.
        let mut street = foreign.clone();
        street.guid = 18;
        street.transform.as_mut().unwrap().position = [50.0, 0.0, 50.0];
        street.location = Some(NativeLocation {
            flags: 2,
            x: 0.0,
            z: 0.0,
            level: 0,
        });
        // The lot of such an object is its own group, so it has lost its place.
        let mut strayed = street.clone();
        strayed.guid = 19;
        strayed.group = lot_id;
        // An empty Location is no refusal, nor is that of an object in its slot.
        let mut empty = ordinary.clone();
        empty.guid = 20;
        empty.location = Some(NativeLocation {
            flags: 2,
            x: 0.0,
            z: 0.0,
            level: i32::MAX,
        });
        let mut held = docked.clone();
        held.guid = 21;
        let link = held.transform.as_mut().unwrap().parent.as_mut();
        link.unwrap().guid = 20;
        let world = NativeObjects::from_saved(states.into_iter().chain([
            cutout,
            unkept,
            roof,
            street,
            strayed,
            empty,
            held,
            book,
            edge,
            running,
            registered,
            attached,
            ordinary,
            mismatched,
            unconfirmed,
            flagged,
            docked,
            foreign,
            border,
        ]))?;
        let (locations, refused) = saved_placed_locations(
            &package,
            &world,
            group,
            &HashMap::from([(lot_id, lot)]),
            |saved| {
                [5, 6, 10, 16].contains(&saved.object)
                    && saved.lot == lot_id
                    && saved.point == [1.75, 0.25]
                    && saved.level == 0
            },
        );
        assert_eq!(locations[&14].room, edge_rooms[1]);
        for guid in [1, 2, 4, 5, 8, 9, 10, 11, 12, 13, 15, 16] {
            let location = &locations[&guid];
            assert_eq!(
                (location.lot, location.level, location.room),
                (lot_id, 0, Some(25)),
                "{guid}"
            );
        }
        assert_eq!(locations[&17].room, Some(0));
        let border = &locations[&22];
        assert_eq!((border.lot, border.room), (lot_id, Some(0)));
        assert_eq!(locations[&18], SavedPlacedLocation::outside(0));
        let refused: std::collections::BTreeMap<_, _> = refused.into_iter().collect();
        assert_eq!(
            refused,
            [
                (3, "no_level"),
                (6, "saved_point"),
                (7, "shape_level"),
                (19, "no_lot"),
            ]
            .into()
        );
        assert!([20, 21].iter().all(|guid| !locations.contains_key(guid)));
        assert_eq!(locations.len() + refused.len() + 2, world.len());

        // Neither 0x80 nor 0x20, on a lot and attached to nothing.
        let mut off = levels_off_the_floor(&world, &locations, |_, id, _| {
            assert_eq!(id, lot_id);
            Some(1)
        });
        off.sort_unstable();
        assert_eq!(off, [1, 2, 5, 10, 11, 12, 14, 16, 22].map(|guid| (guid, 1)));
        for floor in [Some(0), None] {
            let off = levels_off_the_floor(&world, &locations, |_, _, _| floor);
            assert_eq!(off, []);
        }
        Ok(())
    }

    #[test]
    fn a_street_place_of_an_older_save_is_emptied() {
        let lot = SavedLotFootprint {
            frame: NativeGroupFrame::default(),
            dimensions: [10, 10],
            level_range: [0, 1],
        };
        let object = |guid, group, x: f32, flags| NativeObjectState {
            guid,
            group,
            group_origin: [0.0; 3],
            group_heading: 0.0,
            destination_frame: None,
            spatial: NativeSpatialComponents::default(),
            sacs: false,
            audio: false,
            lighting_dimmer: None,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: Some(NativeTransform {
                position: [x, 0.0, 5.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                parent: None,
            }),
            location: Some(NativeLocation {
                flags,
                x,
                z: 5.0,
                level: 0,
            }),
        };
        let mut rider = object(5, 90, 50.0, 0);
        rider.transform.as_mut().unwrap().parent = Some(NativeParent {
            guid: 1,
            slot_hash: 0,
            flags: [0, 0],
        });
        // A car on the street, a Sim on the lot, an object of the lot itself,
        // a kept placement and a rider, whose place follows the car.
        let mut objects = [
            object(1, 90, 50.0, 0x19),
            object(2, 90, 5.0, 0),
            object(3, 42, 50.0, 0),
            object(4, 90, 50.0, 0x80),
            rider,
        ];
        let before = objects.clone();
        super::clear_street_places(&mut objects, 90, &HashMap::from([(42, lot)]));
        assert_eq!(
            objects[0].location,
            Some(NativeLocation {
                flags: 0x19,
                x: 0.0,
                z: 0.0,
                level: i32::MAX,
            })
        );
        for index in 1..5 {
            assert_eq!(objects[index].location, before[index].location);
        }
    }

    /// The figures are those of a resident of Roaring Heights, whose lot has
    /// ten times the turn that it had when she was saved.
    #[test]
    fn a_sim_takes_the_point_under_it_on_a_lot_that_was_turned() {
        let lot = SavedLotFootprint {
            frame: NativeGroupFrame {
                origin: [1447.0, 23.895_264, 1034.0],
                heading: 0.000_872_664_7,
            },
            dimensions: [30, 30],
            level_range: [0, 1],
        };
        let object = |guid, sim, flags| NativeObjectState {
            guid,
            group: 90,
            group_origin: [0.0; 3],
            group_heading: 0.0,
            destination_frame: Some(NativeGroupFrame::default()),
            spatial: NativeSpatialComponents {
                sim,
                ..Default::default()
            },
            sacs: false,
            audio: false,
            lighting_dimmer: None,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: Some(NativeTransform {
                position: [1464.5, 23.899_029, 1063.5],
                rotation: [0.0, 0.0, 0.0, 1.0],
                parent: None,
            }),
            location: Some(NativeLocation {
                flags,
                x: 17.497_425,
                z: 29.501_528,
                level: 0,
            }),
        };
        let mut objects = [
            object(1, true, 2),
            object(2, true, 0x82),
            object(3, false, 2),
        ];
        let before = [objects[1].location, objects[2].location];
        let lots = HashMap::from([(42, lot)]);
        super::follow_sims(&mut objects, &lots);
        let point = objects[0].location.map(|l| [l.x, l.z]).unwrap();
        for (got, wanted) in std::iter::zip(point, [17.474_25, 29.515_26]) {
            assert!((got - wanted).abs() < 0.001, "{point:?}");
        }
        assert_eq!([&objects[1], &objects[2]].map(|o| o.location), before);
        let world = NativeObjects::from_saved(objects).unwrap();
        let sim = world.get(world.handle_for_guid(1).unwrap()).unwrap();
        let place = super::saved_place(sim, &world, 90, &lots, || None, |_| true);
        assert_eq!(place.err(), None);
    }

    #[test]
    fn a_saved_child_in_a_slot_on_the_water_has_a_pose() {
        const SLOT: u32 = 5;
        let key = Tgi {
            type_id: lot::RSLT_TYPE,
            group: 0,
            instance: 1,
        };
        let state = |guid, y, parent| NativeObjectState {
            guid,
            group: 90,
            group_origin: [0.0; 3],
            group_heading: 0.0,
            destination_frame: Some(NativeGroupFrame::default()),
            spatial: NativeSpatialComponents::default(),
            sacs: false,
            audio: false,
            lighting_dimmer: None,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: Some(NativeTransform {
                position: [1.0, y, 3.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                parent,
            }),
            location: None,
        };
        let link = NativeParent {
            guid: 1,
            slot_hash: SLOT,
            flags: [1, 0],
        };
        let states = [state(1, 7.0, None), state(2, 0.0, Some(link))];
        let recorded = || crate::saved_world_objects::tests::recorded(&[]).unwrap();
        let post = SavedWorldObject {
            guid: 1,
            slots: Some(key),
            ..recorded()
        };
        let boat = SavedWorldObject {
            guid: 2,
            transform: Some(lot::PlacementTransform {
                position: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                parent: Some(lot::ParentSlot {
                    object_id: 1,
                    slot_hash: SLOT,
                    flags: [1, 0],
                }),
            }),
            ..recorded()
        };
        let saved = [post, boat];
        let table = |_| {
            let mut table = lot::SlotTable::default();
            table.containment.push(lot::StaticSlot {
                name_hash: SLOT,
                bone_hash: 0,
                flags: Some(0x0088_0008),
                matrix: [[1., 0., 0., 9.], [0., 1., 0., 4.], [0., 0., 1., 0.]],
                offset: None,
            });
            Some(table)
        };
        let place = |sea| {
            let water = super::sea_from(&states, sea);
            let slots = super::saved_static_slots(&saved, &water, table, |_, _| None);
            NativeObjects::from_saved_with_links(states.clone(), slots)
                .unwrap()
                .world_pose(2)
                .map(|pose| pose.position)
        };
        assert_eq!(place(Some(5.5)), Some([11.0, 5.5, 6.0]));
        assert_eq!(place(None), None, "a world without water gives no height");
    }

    #[test]
    fn a_child_in_a_slot_that_its_parent_lacks_hangs_on_nothing() {
        const SLOT: u32 = 5;
        let table = |name_hash| {
            let mut table = lot::SlotTable::default();
            table.containment.push(lot::StaticSlot {
                name_hash,
                bone_hash: 0,
                flags: Some(1),
                matrix: [[1., 0., 0., 9.], [0., 1., 0., 0.], [0., 0., 1., 0.]],
                offset: None,
            });
            table
        };
        let resource = |instance| Tgi {
            type_id: lot::RSLT_TYPE,
            group: 0,
            instance,
        };
        let object = |guid, parent: Option<(u64, bool)>, slots: u64| NativeObjectState {
            guid,
            group: 90,
            group_origin: [0.0; 3],
            group_heading: 0.0,
            destination_frame: Some(NativeGroupFrame::default()),
            spatial: NativeSpatialComponents::default(),
            sacs: false,
            audio: false,
            lighting_dimmer: None,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: (slots != 0).then(|| resource(slots)),
            managed_record: None,
            transform: Some(NativeTransform {
                position: [1.0, 2.0, 3.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                parent: parent.map(|(guid, bone)| NativeParent {
                    guid,
                    slot_hash: SLOT,
                    flags: [1, u8::from(bone)],
                }),
            }),
            location: None,
        };
        // Holders with the slot, without it and with a table that cannot be read.
        let mut objects = [
            object(1, None, 1),
            object(2, None, 2),
            object(3, None, 3),
            object(11, Some((1, false)), 0),
            object(12, Some((2, false)), 0),
            object(13, Some((3, false)), 0),
            object(14, Some((2, true)), 0),
        ];
        super::free_lost_children(&mut objects, |key| match key.instance {
            1 => Some(table(SLOT)),
            2 => Some(table(SLOT + 1)),
            _ => None,
        });
        let holders = objects
            .each_ref()
            .map(|o| o.transform.unwrap().parent.map(|parent| parent.guid));
        assert_eq!(holders[3..], [Some(1), None, Some(3), Some(2)]);
        let world = NativeObjects::from_saved(objects).unwrap();
        assert_eq!(world.world_pose(12).unwrap().position, [1.0, 2.0, 3.0]);
        assert!(world.world_pose(13).is_none());
    }

    #[test]
    fn a_saved_point_is_on_the_first_listed_lot_whose_rotated_frame_holds_it() {
        let lot = SavedLotFootprint {
            frame: NativeGroupFrame {
                origin: [10.0, 0.0, 20.0],
                heading: std::f32::consts::FRAC_PI_2,
            },
            dimensions: [4, 6],
            level_range: [-2, 1],
        };
        let position = [13.0, 0.0, 18.0];
        let local = lot.local_position(position);
        assert!((local[0] - 2.0).abs() < 0.0001 && (local[1] - 3.0).abs() < 0.0001);
        let mut lots = HashMap::from([(42, lot)]);
        let lot_at = |lots: &_, position, order: Option<&[u64]>| {
            saved_lot_at_position(lots, position, || order).map(|(id, ..)| id)
        };
        assert_eq!(lot_at(&lots, position, None), Ok(42));
        assert_eq!(lot_at(&lots, lot.frame.origin, None), Ok(42));
        assert_eq!(lot_at(&lots, [100.0, 0.0, 18.0], None), Err("no_lot"));
        lots.insert(43, lot);
        for (order, expected) in [
            (Some(&[42, 43][..]), Ok(42)),
            (Some(&[43, 42]), Ok(43)),
            (Some(&[42]), Err("two_lots")),
            (None, Err("two_lots")),
        ] {
            assert_eq!(lot_at(&lots, position, order), expected, "{order:?}");
        }
    }

    /// The points are those of saved windows, curtains and wall lamps.
    #[test]
    fn a_saved_point_may_be_snapped_to_the_middle_of_a_tile() {
        for (point, saved, expected) in [
            // The last digits differ from one run to the next.
            ([1.75, 0.25], [1.7500002, 0.25], true),
            ([5.146_423, 19.853_577], [5.5, 19.5], true),
            ([2.853_576_7, 17.853_577], [2.5, 17.5], true),
            ([6.999_511, 6.292_359], [7.5, 6.5], true),
            ([0.15, 0.85], [0.0, 0.5], true),
            // Off the half tiles, or a tile away.
            ([1.75, 0.25], [1.75, 0.3], false),
            ([1.75, 0.25], [2.75, 0.5], false),
        ] {
            assert_eq!(
                is_saved_point(point, saved),
                expected,
                "{point:?} {saved:?}"
            );
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires the Aurora Skies P01 saved world and OPENHOOD_GAME_DIR"]
fn saved_lots_find_rain_puddles() -> Result<()> {
    use crate::rain_puddles::{admissible_parts, puddles, Drained, Noise};

    let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("missing P01 save world")?;
    let package = std::sync::Arc::new(oh_dbpf::Package::open(std::path::PathBuf::from(path))?);
    let game = std::path::PathBuf::from(
        std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
    );
    let install = oh_vfs::GameInstall::discover_with_user_content(&game, None)?;
    let scratch = tempfile::tempdir()?;
    let vfs = oh_vfs::Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;
    let resource = vfs
        .get(&Tgi {
            type_id: crate::rain_puddles::NOISE_TYPE,
            group: crate::rain_puddles::NOISE_GROUP,
            instance: crate::rain_puddles::NOISE_INSTANCE,
        })
        .context("missing puddle noise map")?;
    let bytes = vfs.read(&resource)?;
    let texture = oh_formats::texture::parse(&bytes)?;
    let (width, height) = texture
        .mips()
        .first()
        .context("puddle noise map has no mips")?
        .dimensions();
    ensure!(width == height, "puddle noise map is not square");
    let rgba = texture.to_rgba8(0)?;
    let noise = Noise::new(width as usize, rgba.chunks_exact(4).map(|t| t[0]).collect())
        .context("puddle noise map size")?;
    let lots: Vec<u64> = package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LDES)
        .map(|entry| entry.tgi.instance)
        .collect();
    let user = std::env::var_os("OPENHOOD_USER_DIR").context("set OPENHOOD_USER_DIR")?;
    let base = oh_dbpf::Package::open(
        std::path::PathBuf::from(user).join("InstalledWorlds/Aurora Skies.world"),
    )?;
    let water = base
        .entries()
        .iter()
        .find(|entry| entry.tgi.type_id == oh_formats::world_water::TYPE_ID)
        .context("the installed world has no water")?;
    let sea = oh_formats::world_water::parse(&base.read(water)?)?.sea_level;
    let (mut loaded, mut diving, mut parts_total, mut wet_total, mut dry_failures) =
        (0, 0, 0, 0, 0);
    let (mut sheltered, mut drained) = (0, 0);
    for lot_id in &lots {
        match puddle_lot(package.clone(), *lot_id, Some(sea)) {
            Ok(Some(lot)) => {
                loaded += 1;
                let dried = Drained::new(&lot, &noise);
                let parts = admissible_parts(&lot, &noise, &dried);
                parts_total += parts.len();
                wet_total += puddles(&lot, &noise, &parts, 1.).len();
                assert!(puddles(&lot, &noise, &parts, 0.05).is_empty());
                sheltered += crate::rain_puddles::sheltered_parts(&lot).count();
                drained += dried.nodes();
            }
            Ok(None) => diving += 1,
            Err(_) => dry_failures += 1,
        }
    }
    println!(
        "noise {width}x{height}, sea {sea}; {} lots: {loaded} loaded, {diving} diving, {dry_failures} without data; {parts_total} admissible parts, {wet_total} puddles at full wetness; {sheltered} sheltered parts drain {drained} nodes",
        lots.len()
    );
    ensure!(loaded > 0, "no saved lot loaded");
    Ok(())
}

/// What the special lot object search reads of a saved lot.
#[cfg(native_stubs)]
pub(super) struct SpecialLot {
    pub(super) size: crate::special_lot_placement::LotSize,
    pub(super) level_range: [i32; 2],
    pub(super) origin: [f32; 3],
    pub(super) heading: f32,
    heights: Vec<u8>,
    rooms: Option<Vec<u8>>,
}

#[cfg(native_stubs)]
impl SpecialLot {
    /// The level-0 floor height at a lot-local point, without the lot's Y.
    pub(super) fn floor(&self, local: [f32; 2]) -> Result<f32> {
        let heights = lot::floors::HeightGrid::parse(&self.heights)?;
        let layer = u32::try_from(-self.level_range[0])?;
        Ok(heights
            .height(local, layer)
            .context("missing floor height at position")? as f32)
    }

    /// The room of room definition 1 in the tile quarter under a lot-local
    /// point on level 0; 0 off the grid or without one.
    pub(super) fn level_zero_room(&self, local: [f32; 2]) -> Result<i16> {
        let Some(bytes) = &self.rooms else {
            return Ok(0);
        };
        let grid = lot::rooms::parse(bytes)?;
        let [width, depth, _] = grid.dimensions();
        let size = self.size;
        ensure!(
            [width, depth] == [size.width as u32, size.depth as u32],
            "room grid does not match LDES"
        );
        let layer = u32::try_from(-self.level_range[0])?;
        Ok(grid.room(local, layer).unwrap_or(0))
    }
}

/// Reads a saved lot's size, levels, frame, floor heights and the grid of
/// room definition 1.
#[cfg(native_stubs)]
pub(super) fn special_lot(package: &oh_dbpf::Package, lot_id: u64) -> Result<SpecialLot> {
    let ldes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    let desc = lot::parse_description(&ldes)?;
    let heights = read_lot_resource(package, lot::floors::height_grid_key(lot_id))?.into_owned();
    let rooms_key = lot::rooms::definition_key(lot_id, 1);
    let rooms = package.stream(rooms_key)?.map(|bytes| bytes.into_owned());
    let [width, depth] = desc.dimensions.map(i32::try_from);
    Ok(SpecialLot {
        size: crate::special_lot_placement::LotSize {
            width: width?,
            depth: depth?,
            inset: i32::from(desc.houseboat),
        },
        level_range: desc.level_range,
        origin: desc.origin,
        heading: desc.heading,
        heights,
        rooms,
    })
}

#[cfg(test)]
#[test]
fn a_lot_frame_holds_its_border_and_nothing_past_it() {
    let lot = |heading| SavedLotFootprint {
        frame: NativeGroupFrame {
            origin: [100.0, 5.0, 200.0],
            heading,
        },
        dimensions: [30, 20],
        level_range: [0, 1],
    };
    let straight = lot(0.0);
    for inside in [
        [100.0, 200.0],
        [130.0, 220.0],
        [100.0, 220.0],
        [115.5, 207.25],
    ] {
        assert!(
            straight.holds([inside[0], f32::NAN, inside[1]]),
            "{inside:?}"
        );
    }
    for outside in [
        [99.99999, 210.0],
        [130.00002, 210.0],
        [115.0, 199.99998],
        [115.0, 220.00002],
        [f32::NAN, 210.0],
        [115.0, f32::INFINITY],
    ] {
        assert!(
            !straight.holds([outside[0], 5.0, outside[1]]),
            "{outside:?}"
        );
    }
    // A quarter turn maps world +X onto local +Z.
    let turned = lot(std::f32::consts::FRAC_PI_2);
    assert!(turned.holds([110.0, 5.0, 190.0]));
    assert!(!turned.holds([110.0, 5.0, 210.0]));
}

/// An edit of a lot mounts a new package, and no answer of the old one is left.
#[cfg(test)]
#[test]
fn a_moved_lot_frame_is_read_from_the_new_package() -> Result<()> {
    use crate::route_search::world_lot::tests::lot_package_at;
    let lot_at = |x| {
        let package = lot_package_at(5, [x, 0., 40.], 0., [0; 2], &[0, 1]);
        std::sync::Arc::new(package)
    };
    let (old, new) = (lot_at(30.), lot_at(60.));
    for _ in 0..2 {
        for (package, x) in [(&old, 30.5), (&new, 60.5)] {
            assert!(lot_frame_holds(package, 5, [x, 0., 40.5])?);
            assert!(!lot_frame_holds(package, 5, [90.5 - x, 0., 40.5])?);
        }
    }
    drop(old);
    for x in [70., 80., 90.] {
        assert!(lot_frame_holds(&lot_at(x), 5, [x + 0.5, 0., 40.5])?);
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires the Aurora Skies P01 saved world"]
fn every_border_point_a_lot_frame_holds_gets_a_lot_location() -> Result<()> {
    let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("missing P01 save world")?;
    let package = std::sync::Arc::new(oh_dbpf::Package::open(std::path::PathBuf::from(path))?);
    let (mut lots, mut held, mut rounded_out) = (0, 0, 0);
    for entry in package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LOT_LOCATION)
    {
        let placement = oh_formats::lot_routing::parse(&package.read(entry)?)?.placement();
        let id = placement.id();
        let [.., max_x, max_z] = placement.local_bounds();
        let (width, depth) = (max_x - 0.5, max_z - 0.5);
        let height = lot_base_height(&package, id)?;
        lots += 1;
        for step in 0..=24 {
            let along = step as f32 / 24.0;
            for inset in [0.0, 1e-5, 1e-3] {
                for local in [
                    [inset, along * depth],
                    [width - inset, along * depth],
                    [along * width, inset],
                    [along * width, depth - inset],
                ] {
                    // The routing matrix places the point; the lot's own
                    // frame may round it past the border.
                    let [x, _, z] = placement.local_to_world([local[0], 0.0, local[1]]);
                    let position = [x, height, z];
                    if !lot_frame_holds(&package, id, position)? {
                        rounded_out += 1;
                        continue;
                    }
                    held += 1;
                    // The padded routing rectangle must preselect what the frame holds.
                    assert!(placement.contains_world_xz(position), "{id:016X}");
                    lot_location_on_lot(&package, id, position, 2)
                        .with_context(|| format!("lot {id:016X} at {position:?}"))?;
                }
            }
        }
    }
    println!("lots={lots} held={held} rounded_out={rounded_out}");
    assert!(lots > 0 && held > 0 && rounded_out > 0);
    Ok(())
}

#[cfg(test)]
fn lot_base_height(package: &oh_dbpf::Package, lot_id: u64) -> Result<f32> {
    let bytes = read_lot_resource(
        package,
        Tgi {
            type_id: types::LDES,
            group: 0,
            instance: lot_id,
        },
    )?;
    Ok(lot::parse_description(&bytes)?.origin[1])
}
