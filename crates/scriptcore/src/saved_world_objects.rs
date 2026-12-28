//! Exact placement and script links from a selected saved world.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Write};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{IndexEntry, Package, Tgi};
use oh_formats::lot::{self, KeyTable, Placement, PlacementTransform};
use oh_formats::save_objects::{SavedClass, SavedObjects};
use oh_world::native_objects::{NativeLocation, NativeSpatialComponents};

#[cfg(native_stubs)]
use crate::save_handles::new_game::NewScript;

pub(crate) mod deferred_scripts;
#[cfg(native_stubs)]
pub(crate) mod first_save;
mod manager_order;
#[cfg(native_stubs)]
pub(crate) mod new_world;
#[cfg(native_stubs)]
pub(crate) mod refreshed_animation;
#[cfg(native_stubs)]
pub(crate) use manager_order::{edit_lot_manager, world_layers};
pub(crate) mod resource_substitutions;

/// Manager traversal in world order, including the global layer last.
/// Filtering to lot IDs keeps the insertion order of the lot grid.
pub(crate) fn placement_order(package: &Package) -> Result<Vec<u64>> {
    Ok(manager_order::read(package)?.placements)
}

/// Record number of a script that the graph does not hold.
const NO_RECORD: u32 = u32::MAX;
const OBJN: u32 = 0x4D1A_5589;
const LOT_KEYS: u32 = 0x05ED_1226;
pub(crate) const LOT_KEYS_GROUP: u32 = 0x00F0_B54D;
const SCRIPT: u32 = 0x2317_7498;
const SIM: u32 = 0x2270_6efa;
const STEERING: u32 = 0x61bd_317c;
const LOCATION: u32 = 0x4619_22c8;
const FOOTPRINT: u32 = 0xc807_312a;
const MODEL: u32 = 0x2954_e734;
/// Native VisualState component.
const VISUAL_STATE: u32 = 0x50b3_d17c;
const EFFECT: u32 = 0x80d9_1e9e;
const TREE: u32 = 0xc602_cd31;
const GROUP_CLASS: &str = "ScriptCore.ScriptObjectGroup";
const GROUP_DATA_CLASS: &str = "ScriptCore.ScriptObjectGroupData";

/// Saved data from which the host can construct its runtime object registry.
#[derive(Debug)]
pub(crate) struct SavedWorldObjects {
    pub(crate) lot_added: Vec<u64>,
    pub(crate) groups: Vec<SavedWorldGroup>,
    pub(crate) objects: Vec<SavedWorldObject>,
    pub(crate) substitution_requests: Vec<resource_substitutions::SubstitutionRequest>,
    /// Dependency signature tables by group ID; a lot's group shares its lot ID.
    #[cfg(native_stubs)]
    pub(crate) group_signatures: HashMap<u64, resource_substitutions::GroupSignatures>,
}

#[derive(Debug)]
pub(crate) struct SavedWorldGroup {
    pub(crate) key: Tgi,
    pub(crate) data_record: usize,
    pub(crate) origin: [f32; 3],
    pub(crate) heading: f32,
}

#[derive(Debug)]
pub(crate) struct SavedWorldObject {
    pub(crate) guid: u64,
    pub(crate) group_id: u64,
    pub(crate) catalog: Option<Tgi>,
    pub(crate) preset: Option<Tgi>,
    pub(crate) visual: Option<Tgi>,
    pub(crate) signatures: resource_substitutions::SavedSignatures,
    #[cfg(native_stubs)]
    pub(crate) slots: Option<Tgi>,
    #[cfg(native_stubs)]
    pub(crate) plants: Option<lot::PlantGroup>,
    pub(crate) transform: Option<PlacementTransform>,
    pub(crate) location: Option<NativeLocation>,
    #[cfg(native_stubs)]
    pub(crate) elevation: f32,
    pub(crate) spatial: NativeSpatialComponents,
    pub(crate) lighting_dimmer: Option<f32>,
    /// The light resource and the colour of the saved Lighting component.
    #[cfg(native_stubs)]
    pub(crate) lite: Option<Tgi>,
    #[cfg(native_stubs)]
    pub(crate) lighting_color: Option<[f32; 3]>,
    pub(crate) sacs: bool,
    /// NOBJ indices of the drivers the saved SACS component lists.
    #[cfg(native_stubs)]
    pub(crate) sacs_drivers: Vec<i32>,
    pub(crate) audio: bool,
    #[cfg(native_stubs)]
    pub(crate) effect: bool,
    #[cfg(native_stubs)]
    pub(crate) sim_component: bool,
    /// Age and species flags the saved Steering component stores; `None`
    /// without the component or in a record older than version 4.
    #[cfg(native_stubs)]
    pub(crate) steering_flags: Option<u32>,
    pub(crate) model_material: Option<u32>,
    pub(crate) model_source: Option<Tgi>,
    #[cfg(native_stubs)]
    pub(crate) transfer: Option<Box<crate::saved_native_reader::inventory::Extras>>,
    #[cfg(native_stubs)]
    pub(crate) model_bounds: Option<lot::ModelBounds>,
    #[cfg(native_stubs)]
    pub(crate) animation: AnimationComponent,
    #[cfg(native_stubs)]
    pub(crate) animation_rig: Option<Tgi>,
    #[cfg(native_stubs)]
    pub(crate) animation_has_controllers: bool,
    /// Priorities of the saved Animation tracks whose controller is present.
    #[cfg(native_stubs)]
    pub(crate) animation_tracks: Vec<u32>,
    #[cfg(native_stubs)]
    pub(crate) animation_samples: Vec<lot::AnimationSample>,
    /// Tracks that play on from the saved instant.
    #[cfg(native_stubs)]
    pub(crate) animation_motions: Vec<lot::animation::SavedMotion>,
    /// The highest number of a saved controller, whether it plays on or not.
    #[cfg(native_stubs)]
    pub(crate) animation_serial: u32,
    /// Outfit key of the Sim component; `None` without the component or for a null key.
    #[cfg(native_stubs)]
    pub(crate) sim_outfit: Option<Tgi>,
    /// Second Sim key, waiting for the script to complete or abort the swap.
    #[cfg(native_stubs)]
    pub(crate) delayed_outfit: Option<Tgi>,
    pub(crate) visual_state: Option<(u32, u32)>,
    #[cfg(native_stubs)]
    pub(crate) visual_state_flags: Option<u16>,
    /// Saved Footprint component state; `None` without the component or with an unknown key ordinal.
    #[cfg(native_stubs)]
    pub(crate) footprint: Option<crate::footprints::SavedFootprint>,
    #[cfg(native_stubs)]
    pub(crate) script_class: Option<std::sync::Arc<str>>,
    pub(crate) script: Option<SavedScriptLink>,
}

/// Whether a saved object has an Animation component.
#[cfg(native_stubs)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AnimationComponent {
    /// The record lists it, or the catalog of a refreshed object adds it.
    /// It may have neither a rig nor any other state.
    Present,
    /// The record does not list it and nothing adds it.
    Absent,
    /// The record does not list it, and whether the catalog adds it is not
    /// known: see [`refreshed_animation::resolve`].
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SavedScriptLink {
    pub(crate) task_stack_index: i32,
    pub(crate) managed_record: u32,
    pub(crate) allow_catalog_class_update: bool,
}

/// Native object GUID and both indices passed to the managed save probe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub(crate) struct SavedScriptBinding {
    pub(crate) guid: u64,
    pub(crate) managed_record: u32,
    pub(crate) task_stack_index: i32,
}

impl SavedWorldObjects {
    pub(crate) fn script_bindings(&self) -> impl Iterator<Item = SavedScriptBinding> + '_ {
        self.objects.iter().filter_map(|object| {
            object.script.map(|script| SavedScriptBinding {
                guid: object.guid,
                managed_record: script.managed_record,
                task_stack_index: script.task_stack_index,
            })
        })
    }

    /// The objects that were saved without their script. The original makes a
    /// new one of the class that the placement names.
    #[cfg(native_stubs)]
    pub(crate) fn scripts_to_create(&self) -> Vec<NewScript> {
        let mut bindings_before = 0;
        let mut missing = Vec::new();
        for object in &self.objects {
            if object.script.is_some() {
                bindings_before += 1;
            } else if let Some(class) = object.script_class.as_deref().filter(|c| !c.is_empty()) {
                missing.push(NewScript {
                    guid: object.guid,
                    class: class.into(),
                    bindings_before,
                });
            }
        }
        missing
    }

    #[cfg(native_stubs)]
    pub(crate) fn driver_owners(&self) -> HashMap<usize, u64> {
        driver_owners(&self.objects)
    }
}

/// The object whose component lists a driver, by the driver's ordinal.
#[cfg(native_stubs)]
pub(crate) fn driver_owners(objects: &[SavedWorldObject]) -> HashMap<usize, u64> {
    objects
        .iter()
        .flat_map(|object| {
            let drivers = object.sacs_drivers.iter();
            drivers.filter_map(|&ordinal| Some((usize::try_from(ordinal).ok()?, object.guid)))
        })
        .collect()
}

/// Every container of a save shares the native table of its world. One with a
/// table of its own has local indices, which would name other objects there.
pub(crate) fn require_world_natives(placements: &lot::Placements<'_>) -> Result<()> {
    ensure!(
        !placements.has_own_natives(),
        "saved placements have their own native objects"
    );
    Ok(())
}

/// Two layouts of installed worlds that the writer cannot produce. A save with
/// such a record must not load, or its next save would shift what follows.
pub(crate) fn require_saved_component(kind: u32, version: u16) -> Result<()> {
    let name = match (kind, version) {
        (LOCATION, 2) => "Location",
        (MODEL, 13) => "Model",
        _ => return Ok(()),
    };
    anyhow::bail!("{name} version {version} cannot be saved")
}

/// Reads all joined groups without guessing where one placement ends.
pub(crate) fn parse(package: &Package, graph: &SavedObjects<'_>) -> Result<SavedWorldObjects> {
    let mut resources = HashMap::new();
    for entry in package.entries().iter().filter(|entry| {
        matches!(
            (entry.tgi.type_id, entry.tgi.group),
            (OBJN, 0) | (LOT_KEYS, LOT_KEYS_GROUP)
        )
    }) {
        ensure!(
            resources.insert(entry.tgi, entry).is_none(),
            "duplicate saved placement resource"
        );
    }

    let classes: Vec<_> = graph.classes().collect();
    let mut groups = Vec::new();
    let mut group_records = HashMap::new();
    let mut objects = Vec::new();
    let mut substitution_requests = Vec::new();
    #[cfg(native_stubs)]
    let mut group_signatures = HashMap::new();
    let mut guids = HashSet::new();
    let mut task_stack_slots = HashSet::new();
    let mut managed_records = HashSet::new();
    let mut standing = Standing::default();
    for index in 0..graph.record_count() {
        let Some((class, body)) = graph.typed_record(index) else {
            continue;
        };
        if classes[class].plain_name() != Some(GROUP_CLASS) {
            continue;
        }
        let (group_id, data_record) = group_identity(graph, &classes, body)
            .with_context(|| format!("invalid saved group record {index}"))?;
        ensure!(
            group_records.insert(group_id, data_record).is_none(),
            "duplicate saved object group"
        );
    }
    let manager_order = manager_order::read(package)?;
    for group_id in manager_order.placements {
        let data_record = group_records
            .remove(&group_id)
            .context("native manager has no saved object group")?;
        let key = Tgi {
            type_id: OBJN,
            group: 0,
            instance: group_id,
        };
        let objn = read_resource(package, &resources, key).context("read saved placements")?;
        let placements = lot::parse_placements(&objn).context("parse saved placement header")?;
        require_world_natives(&placements)?;
        let signatures = resource_substitutions::GroupSignatures::read(&objn)
            .context("read saved placement dependency signatures")?;
        let keys_key = Tgi {
            type_id: LOT_KEYS,
            group: LOT_KEYS_GROUP,
            instance: group_id,
        };
        let key_bytes =
            read_resource(package, &resources, keys_key).context("read saved placement keys")?;
        let keys =
            lot::parse_editable_key_table(&key_bytes).context("parse saved placement keys")?;
        groups.push(SavedWorldGroup {
            key,
            data_record,
            origin: placements.origin,
            heading: placements.heading,
        });

        let mut row = 0usize;
        let mut join = Ok(());
        placements
            .read_records(&keys, |placement| {
                standing.add(&placement.animation_standing);
                if join.is_ok() {
                    join = (|| {
                        for &kind in &placement.prefix.components {
                            if let Some(&version) = placements.component_versions.get(&kind) {
                                require_saved_component(kind, version)?;
                            }
                        }
                        let script = saved_script(graph, &classes, &placement)?;
                        let object =
                            join_placement(&keys, &signatures, group_id, placement, script)?;
                        ensure!(guids.insert(object.guid), "duplicate saved object GUID");
                        if let Some(script) = object.script {
                            ensure!(
                                script.task_stack_index < 0
                                    || task_stack_slots.insert(script.task_stack_index),
                                "duplicate saved task-stack slot"
                            );
                            ensure!(
                                managed_records.insert(script.managed_record),
                                "multiple native placements reference the same managed record"
                            );
                        }
                        substitution_requests.extend(
                            resource_substitutions::SubstitutionRequest::from_object(&object),
                        );
                        objects.push(object);
                        Ok(())
                    })()
                    .with_context(|| format!("join saved group {group_id:016X}, placement {row}"));
                }
                row += 1;
            })
            .with_context(|| format!("parse placements for saved group {group_id:016X}"))?;
        join?;
        #[cfg(native_stubs)]
        group_signatures.insert(group_id, signatures);
    }

    ensure!(
        !groups.is_empty(),
        "save has no supported native object groups"
    );
    ensure!(
        group_records.is_empty(),
        "saved object group is absent from native manager lists"
    );
    ensure!(
        resources.keys().filter(|key| key.type_id == OBJN).count() == groups.len(),
        "saved placements have no managed group"
    );
    ensure!(
        objects.iter().all(|object| {
            object
                .transform
                .as_ref()
                .and_then(|transform| transform.parent.as_ref())
                .map_or(true, |parent| {
                    parent.object_id != object.guid && guids.contains(&parent.object_id)
                })
        }),
        "saved placements have a dangling parent object"
    );
    if let Some(line) = standing.line() {
        let _ = writeln!(io::stdout().lock(), "BOOT_STAGE\t{line}");
    }
    Ok(SavedWorldObjects {
        groups,
        objects,
        substitution_requests,
        #[cfg(native_stubs)]
        group_signatures,
        lot_added: manager_order.lot_added,
    })
}

/// Counts the saved controllers that moved their object and cannot go on after
/// loading: the object stands in the saved pose until a script animates it
/// again.
#[derive(Default)]
struct Standing {
    objects: usize,
    controllers: BTreeMap<&'static str, usize>,
}

impl Standing {
    fn add(&mut self, moving: &[&'static str]) {
        self.objects += usize::from(!moving.is_empty());
        for name in moving {
            *self.controllers.entry(name).or_default() += 1;
        }
    }

    fn line(&self) -> Option<String> {
        let counts: Vec<_> = self
            .controllers
            .iter()
            .map(|(name, count)| format!("{count} {name}"))
            .collect();
        (!counts.is_empty()).then(|| {
            format!(
                "Some saved animations do not run on, {} objects stand in their saved pose ({})",
                self.objects,
                counts.join(", ")
            )
        })
    }
}

fn group_identity(
    graph: &SavedObjects<'_>,
    classes: &[SavedClass<'_>],
    body: &[u8],
) -> Result<(u64, usize)> {
    let [id @ .., a, b, c, d] = <[u8; 12]>::try_from(body).context("saved group body size")?;
    let target = u32::from_le_bytes([a, b, c, d])
        .checked_sub(1)
        .context("saved group data reference is null")?;
    let (class, _) = graph
        .typed_record(target as usize)
        .context("saved group data reference is invalid")?;
    ensure!(
        classes[class].plain_name() == Some(GROUP_DATA_CLASS),
        "saved group data reference has the wrong type"
    );
    Ok((u64::from_le_bytes(id), target as usize))
}

fn read_resource<'a>(
    package: &'a Package,
    resources: &HashMap<Tgi, &'a IndexEntry>,
    key: Tgi,
) -> Result<Cow<'a, [u8]>> {
    let entry = resources.get(&key).context("missing exact resource key")?;
    let bytes = package.read(entry)?;
    ensure!(
        bytes.len() == entry.mem_size as usize,
        "incorrect saved resource size"
    );
    Ok(bytes)
}

/// The managed record that the Script component of a placement names, or
/// `None` for an object that was saved without its script.
fn saved_script(
    graph: &SavedObjects<'_>,
    classes: &[SavedClass<'_>],
    placement: &Placement<'_>,
) -> Result<Option<SavedScriptLink>> {
    let Some(script) = placement.script else {
        ensure!(
            !placement.prefix.components.contains(&SCRIPT),
            "saved script link uses an unsupported layout"
        );
        return Ok(None);
    };
    if script.managed_record == NO_RECORD {
        return Ok(None);
    }
    ensure!(
        script.task_stack_index >= -1,
        "saved task-stack slot is out of range"
    );
    let (class, _) = graph
        .typed_record(script.managed_record as usize)
        .context("invalid saved managed record reference")?;
    ensure!(
        classes[class].plain_name() == Some(script.class_name),
        "saved managed record type does not match its native script"
    );
    Ok(Some(SavedScriptLink {
        task_stack_index: script.task_stack_index,
        managed_record: script.managed_record,
        allow_catalog_class_update: script.flag != 0,
    }))
}

fn join_placement(
    keys: &KeyTable<'_>,
    signatures: &resource_substitutions::GroupSignatures,
    group_id: u64,
    placement: Placement<'_>,
    script: Option<SavedScriptLink>,
) -> Result<SavedWorldObject> {
    #[cfg(native_stubs)]
    let transfer = crate::saved_native_reader::inventory::from_placement(&placement, keys);
    let prefix = placement.prefix;
    ensure!(prefix.id != 0, "saved object GUID is null");
    // A failed lookup of these three leaves the key null and does not end the
    // reading of the object. Installed worlds have such references.
    let key = |ordinal| resolve_key(keys, ordinal).ok().flatten();
    let catalog = key(prefix.catalog_ref);
    let visual = key(prefix.visual_ref);
    Ok(SavedWorldObject {
        guid: prefix.id,
        group_id,
        catalog,
        preset: key(prefix.preset_ref),
        visual,
        signatures: signatures.signatures(catalog, visual),
        #[cfg(native_stubs)]
        slots: placement
            .slots_ref
            .map(|ordinal| resolve_key(keys, ordinal))
            .transpose()
            .context("saved slot table reference")?
            .flatten(),
        #[cfg(native_stubs)]
        plants: placement.plants,
        transform: placement.transform,
        #[cfg(native_stubs)]
        elevation: placement.location_elevation.unwrap_or_default(),
        location: placement.location.map(|location| NativeLocation {
            flags: location.flags,
            x: location.x,
            z: location.z,
            level: location.level,
        }),
        spatial: NativeSpatialComponents {
            physics_visible_for_los: placement.physics_visible_for_los,
            sim: prefix.components.contains(&SIM),
            steering: prefix.components.contains(&STEERING),
            steering_kind: placement.steering_kind.unwrap_or_default(),
            footprint: prefix.components.contains(&FOOTPRINT),
            slots: placement.slots_ref.is_some(),
            model: prefix.components.contains(&MODEL),
            effect: prefix.components.contains(&EFFECT),
            tree: prefix.components.contains(&TREE),
            // A new index record admits queries; a VisualState component
            // then sets that from its bit 0.
            query_visible: match placement.visual_state_flags {
                Some(flags) => flags & 1 != 0,
                None => !prefix.components.contains(&VISUAL_STATE),
            },
        },
        sacs: prefix.components.contains(&lot::SACS_COMPONENT),
        #[cfg(native_stubs)]
        sacs_drivers: placement.sacs_drivers.clone(),
        audio: prefix.components.contains(&0x3fc4_0859),
        #[cfg(native_stubs)]
        effect: prefix.components.contains(&EFFECT),
        #[cfg(native_stubs)]
        sim_component: prefix.components.contains(&0x2270_6efa),
        #[cfg(native_stubs)]
        steering_flags: placement.steering_flags,
        lighting_dimmer: placement.lighting_dimmer,
        #[cfg(native_stubs)]
        lite: placement.lighting_ref.and_then(key),
        #[cfg(native_stubs)]
        lighting_color: placement.lighting_color,
        model_material: placement.model_material,
        #[cfg(native_stubs)]
        transfer,
        #[cfg(native_stubs)]
        model_bounds: placement.model_bounds.map(known_box),
        // The writer lists every component of the object, with or without
        // state, so a listed one exists.
        #[cfg(native_stubs)]
        animation: if placement.animation_ref.is_some() {
            AnimationComponent::Present
        } else {
            AnimationComponent::Unknown
        },
        #[cfg(native_stubs)]
        animation_rig: placement
            .animation_ref
            .map(|ordinal| resolve_key(keys, ordinal))
            .transpose()
            .context("saved animation resource reference")?
            .flatten(),
        #[cfg(native_stubs)]
        animation_has_controllers: placement.animation_controller_count != 0,
        #[cfg(native_stubs)]
        animation_tracks: placement.animation_tracks,
        #[cfg(native_stubs)]
        animation_samples: placement.animation_samples,
        #[cfg(native_stubs)]
        animation_motions: placement.animation_motions,
        #[cfg(native_stubs)]
        animation_serial: placement.animation_serial,
        #[cfg(native_stubs)]
        sim_outfit: placement
            .sim_outfit_refs
            .map(|[outfit, _]| resolve_key(keys, outfit))
            .transpose()
            .context("saved Sim outfit reference")?
            .flatten(),
        #[cfg(native_stubs)]
        delayed_outfit: placement.sim_outfit_refs.and_then(|[_, delayed]| {
            // A failed lookup leaves the newly created component's key null.
            resolve_key(keys, delayed).ok().flatten()
        }),
        model_source: placement
            .model_keys
            .and_then(|ordinals| keys.keys.get(&ordinals[0]).copied())
            .filter(|k| k.type_id != 0),
        visual_state: placement.visual_state,
        #[cfg(native_stubs)]
        visual_state_flags: placement.visual_state_flags,
        #[cfg(native_stubs)]
        script_class: placement.script.map(|s| s.class_name.into()),
        #[cfg(native_stubs)]
        footprint: placement.footprint.and_then(|footprint| {
            let key = |ordinal| resolve_key(keys, ordinal).ok();
            Some(crate::footprints::SavedFootprint {
                registered: footprint.flags & 1 != 0,
                angle: placement.location_angle,
                resources: [key(footprint.primary_ref)?, key(footprint.secondary_ref)?],
                states: [footprint.primary_states, footprint.secondary_states],
            })
        }),
        script,
    })
}

fn resolve_key(keys: &KeyTable<'_>, ordinal: u16) -> Result<Option<Tgi>> {
    let key = keys
        .keys
        .get(&ordinal)
        .copied()
        .context("missing lot key ordinal")?;
    Ok((key.type_id != 0 || key.group != 0 || key.instance != 0).then_some(key))
}

/// OpenHood once wrote created objects with 25 zero bytes for the state and
/// the box. Reading the proxy again restores their box, and leaves the box
/// of a model without extent at zero.
#[cfg(native_stubs)]
fn known_box(saved: lot::ModelBounds) -> lot::ModelBounds {
    if saved.corners.as_flattened().iter().any(|&edge| edge != 0.) {
        return saved;
    }
    lot::ModelBounds {
        proxy_state: u8::MAX,
        corners: crate::saved_native_reader::INITIAL_MODEL_BOUNDS,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;
    use oh_formats::{save_objects, types};

    pub(super) const GROUP: u64 = 31;
    pub(super) const OBJECT: u64 = 1_000_000_001;
    pub(super) const CLASS: &str = "Fixture.Object";
    const ORIGIN: [f32; 3] = [2.5, -1.0, 4.0];
    const HEADING: f32 = 0.25;
    const CATALOG: Tgi = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 17,
    };

    pub(super) fn put_word(bytes: &mut Vec<u8>, word: u32) {
        bytes.extend_from_slice(&word.to_le_bytes());
    }

    fn graph_bytes() -> Vec<u8> {
        let mut bytes = b"\0\x05\0\0OBJS".to_vec();
        put_word(&mut bytes, 3);
        put_word(&mut bytes, 3);
        bytes.resize(28, 0);
        let mut offsets = Vec::new();
        for class in 0..3 {
            offsets.push(bytes.len() as u32);
            bytes.push(0x10);
            put_word(&mut bytes, class);
            if class == 0 {
                bytes.extend_from_slice(&GROUP.to_le_bytes());
                put_word(&mut bytes, 2);
            }
        }
        let index_start = bytes.len() as u32;
        for offset in offsets {
            put_word(&mut bytes, offset);
        }
        let class_start = bytes.len() as u32;
        for name in [GROUP_CLASS, GROUP_DATA_CLASS, CLASS] {
            bytes.extend_from_slice(&[0, name.len() as u8]);
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(0x7F);
        }
        let key_start = bytes.len() as u32;
        put_word(&mut bytes, 0);
        for (offset, word) in [(16, class_start), (20, index_start), (24, key_start)] {
            bytes[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    pub(super) fn placement_bytes(
        class: &str,
        guids: &[u64],
        components: &[(u32, u16, &[u8])],
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        for word in [20, 1, types::OBJK, 0, 1, types::VPXY, 0] {
            put_word(&mut bytes, word);
        }
        for coordinate in ORIGIN.into_iter().chain([HEADING]) {
            put_word(&mut bytes, coordinate.to_bits());
        }
        for word in [0, 0, 0] {
            put_word(&mut bytes, word);
        }
        let mut records = Vec::new();
        for guid in guids {
            records.extend_from_slice(&guid.to_le_bytes());
            for word in [10, 2 + components.len() as u32, SCRIPT, LOCATION] {
                put_word(&mut records, word);
            }
            for &(hash, _, _) in components {
                put_word(&mut records, hash);
            }
            records.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
            put_word(&mut records, 6);
            put_word(&mut records, class.len() as u32);
            records.extend_from_slice(class.as_bytes());
            records.push(1);
            put_word(&mut records, 2);
            put_word(&mut records, 0);
            for word in [0, 0, 0, i32::MAX as u32, 0, 0.001_f32.to_bits()] {
                put_word(&mut records, word);
            }
            for &(_, _, body) in components {
                records.extend_from_slice(body);
            }
        }
        put_word(&mut records, 0);
        put_word(&mut bytes, records.len() as u32);
        put_word(&mut bytes, guids.len() as u32);
        bytes.extend_from_slice(&records);
        for word in [SCRIPT, 4, 6 << 16, LOCATION, 4, 4 << 16] {
            put_word(&mut bytes, word);
        }
        for &(hash, version, _) in components {
            for word in [hash, 4, u32::from(version) << 16] {
                put_word(&mut bytes, word);
            }
        }
        bytes
    }

    fn package(
        class: &str,
        guids: &[u64],
        key_group: u32,
        components: &[(u32, u16, &[u8])],
    ) -> Result<Package> {
        package_of(
            &placement_bytes(class, guids, components),
            &key_bytes(),
            key_group,
        )
    }

    /// Records of [`world_graph`] that a loader looks for.
    #[cfg(native_stubs)]
    pub(crate) const LOT_RECORD: usize = 5;
    #[cfg(native_stubs)]
    pub(crate) const HOUSEHOLD_RECORD: usize = 6;
    #[cfg(native_stubs)]
    pub(crate) const MEMBER_RECORD: usize = 10;
    #[cfg(native_stubs)]
    pub(crate) const PLAYED: oh_formats::save_metadata::ActiveHousehold =
        oh_formats::save_metadata::ActiveHousehold {
            household_id: 31,
            lot_id: 44,
        };

    /// The graph of a world without described lots that [`PLAYED`] is played
    /// in. Each `lost` record is a null, as for an object whose fields threw.
    #[cfg(native_stubs)]
    fn world_graph(lost: &[usize]) -> Vec<u8> {
        const LIST: &str = "System.Collections.Generic.List`1";
        const SIM: &str = "Sims3.Gameplay.CAS.SimDescription";
        type Class<'a> = (&'a [&'a str], &'a [(&'a str, u8)]);
        let classes: [Class<'_>; 10] = [
            (&[GROUP_CLASS], &[]),
            (&[GROUP_DATA_CLASS], &[("mObjects", 1)]),
            (&[CLASS], &[]),
            (&[LIST, "System.Object"], &[]),
            (&["System.Object"], &[]),
            (&["Sims3.Gameplay.Core.Lot+SavedData"], &[]),
            (
                &["Sims3.Gameplay.CAS.Household"],
                &[("mHouseholdId", 15), ("mLotId", 15), ("mMembers", 1)],
            ),
            (
                &["Sims3.Gameplay.CAS.Household+Members"],
                &[("mAllSimDescriptions", 1)],
            ),
            (&[LIST, SIM], &[]),
            (&[SIM], &[("mSimDescriptionId", 15), ("mHousehold", 1)]),
        ];
        let object = |class: u32, fields: &[u32]| {
            let mut record = vec![0x10];
            put_word(&mut record, class);
            fields.iter().for_each(|&word| put_word(&mut record, word));
            record
        };
        let array = |class: u32, item: u32| {
            let mut record = vec![0x11];
            put_word(&mut record, 1);
            record.push(0x10);
            put_word(&mut record, class);
            put_word(&mut record, item);
            record
        };
        // References count from one.
        let mut records = [
            object(0, &[GROUP as u32, 0, 2]),
            object(1, &[4]),
            object(2, &[]),
            object(3, &[5]),
            array(4, 6),
            object(5, &[]),
            object(
                6,
                &[PLAYED.household_id as u32, 0, PLAYED.lot_id as u32, 0, 8],
            ),
            object(7, &[9]),
            object(8, &[10]),
            array(9, 11),
            object(9, &[71, 0, 7]),
        ];
        for &index in lost {
            records[index] = vec![0];
        }

        let mut bytes = b"\0\x05\0\0OBJS".to_vec();
        put_word(&mut bytes, classes.len() as u32);
        put_word(&mut bytes, records.len() as u32);
        bytes.resize(28, 0);
        let mut offsets = Vec::new();
        for record in records {
            put_word(&mut offsets, bytes.len() as u32);
            bytes.extend(record);
        }
        let index_start = bytes.len() as u32;
        bytes.extend(offsets);
        let class_start = bytes.len() as u32;
        let put_name = |bytes: &mut Vec<u8>, name: &str| {
            bytes.push(name.len() as u8);
            bytes.extend(name.as_bytes());
        };
        for (names, fields) in classes {
            if names.len() > 1 {
                bytes.push(0x20);
            }
            for name in names {
                bytes.push(0);
                put_name(&mut bytes, name);
            }
            bytes.push(fields.len() as u8);
            for &(name, kind) in fields {
                put_name(&mut bytes, name);
                bytes.push(kind);
            }
        }
        let key_start = bytes.len() as u32;
        put_word(&mut bytes, 0);
        for (offset, word) in [(16, class_start), (20, index_start), (24, key_start)] {
            bytes[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    /// The bytes of a world with objects of one class and the records of
    /// their scripts. The graph has only record 2 for them, and the scripts
    /// failed to save its `lost` records.
    #[cfg(native_stubs)]
    pub(crate) fn world_bytes(objects: &[(u64, u32)], lost: &[usize]) -> Result<Vec<u8>> {
        let guids: Vec<_> = objects.iter().map(|(guid, _)| *guid).collect();
        let mut placements = placement_bytes(CLASS, &guids, &[]);
        let link = [CLASS.as_bytes(), &[1, 2, 0, 0, 0, 0, 0, 0, 0]].concat();
        let mut at = 0;
        for (_, record) in objects {
            let found = placements[at..]
                .windows(link.len())
                .position(|bytes| bytes == link);
            at += found.context("no script link")? + link.len();
            if *record != 2 {
                placements[at - 8..at - 4].copy_from_slice(&record.to_le_bytes());
                placements[at - 4..at].copy_from_slice(&u32::MAX.to_le_bytes());
            }
        }
        let world = package_of(&placements, &key_bytes(), LOT_KEYS_GROUP)?;
        let mut writer = PackageWriter::new();
        for entry in world
            .entries()
            .iter()
            .filter(|entry| entry.tgi != manager_order::ROOT_LIST)
        {
            writer.add(entry.tgi, &world.read(entry)?, false)?;
        }
        // The only group is a layer, so it can be the one outside the lots.
        let mut roots = [2u32.to_le_bytes(), 1u32.to_le_bytes()].concat();
        roots.extend(GROUP.to_le_bytes());
        roots.extend(2u32.to_le_bytes());
        writer.add(manager_order::ROOT_LIST, &roots, false)?;
        let layer = Tgi {
            type_id: manager_order::LAYER,
            group: 0,
            instance: GROUP,
        };
        writer.add(layer, &[4, 0, 0, 0, 0, 0, 0, 0, 0, 0], false)?;
        writer.add(
            crate::save_slot::SAVE_OBJECTS_KEY,
            &world_graph(lost),
            false,
        )?;
        Ok(writer.finish()?)
    }

    /// A save keeps such an object, and the game makes its script again.
    #[cfg(native_stubs)]
    #[test]
    fn an_object_saved_without_its_script_gets_a_new_one() -> Result<()> {
        let objects = [
            (OBJECT, NO_RECORD),
            (OBJECT + 1, 2),
            (OBJECT + 2, NO_RECORD),
        ];
        let bytes = world_bytes(&objects, &[])?;
        let graph_bytes = world_graph(&[]);
        let graph = save_objects::parse(&graph_bytes)?;
        let saved = parse(&Package::from_bytes(bytes)?, &graph)?;
        let bound: Vec<_> = saved.script_bindings().map(|row| row.guid).collect();
        assert_eq!(bound, [OBJECT + 1]);
        let made: Vec<_> = saved
            .scripts_to_create()
            .into_iter()
            .map(|new| (new.guid, new.class.into_string(), new.bindings_before))
            .collect();
        let class = CLASS.to_owned();
        assert_eq!(made, [(OBJECT, class.clone(), 0), (OBJECT + 2, class, 1)]);
        Ok(())
    }

    /// The saved object whose record lists these components besides Script
    /// and Location, each with its version and its bytes.
    #[cfg(native_stubs)]
    pub(crate) fn recorded(components: &[(u32, u16, &[u8])]) -> Result<SavedWorldObject> {
        let graph_bytes = graph_bytes();
        let graph = save_objects::parse(&graph_bytes)?;
        let package = package(CLASS, &[OBJECT], LOT_KEYS_GROUP, components)?;
        parse(&package, &graph)?.objects.pop().context("no object")
    }

    fn package_of(placements: &[u8], keys: &[u8], key_group: u32) -> Result<Package> {
        let mut writer = PackageWriter::new();
        let mut list = [2u32.to_le_bytes(), 1u32.to_le_bytes()].concat();
        list.extend(GROUP.to_le_bytes());
        list.extend(1u32.to_le_bytes());
        writer.add(manager_order::ROOT_LIST, &list, false)?;
        writer.add(
            Tgi {
                type_id: OBJN,
                group: 0,
                instance: GROUP,
            },
            placements,
            false,
        )?;
        writer.add(
            Tgi {
                type_id: LOT_KEYS,
                group: key_group,
                instance: GROUP,
            },
            keys,
            false,
        )?;
        Ok(Package::from_bytes(writer.finish()?)?)
    }

    pub(super) fn key_bytes() -> Vec<u8> {
        let mut keys = vec![3, 0, 0];
        put_word(&mut keys, 4);
        put_word(&mut keys, CATALOG.type_id);
        put_word(&mut keys, CATALOG.group);
        keys.extend_from_slice(&CATALOG.instance.to_le_bytes());
        keys.extend_from_slice(&[0, 0]);
        keys.extend_from_slice(&[0; 16]);
        keys.extend_from_slice(&[1, 0]);
        for ordinal in [2u16, 3] {
            put_word(&mut keys, types::SIMO);
            put_word(&mut keys, 7);
            keys.extend_from_slice(&(0x1_0000_0000u64 + u64::from(ordinal)).to_le_bytes());
            keys.extend(ordinal.to_le_bytes());
        }
        keys
    }

    #[cfg(native_stubs)]
    #[test]
    fn current_and_delayed_sim_outfits_resolve_independently() -> Result<()> {
        let graph_bytes = graph_bytes();
        let graph = save_objects::parse(&graph_bytes)?;
        let key = |ordinal: u64| {
            Some(Tgi {
                type_id: types::SIMO,
                group: 7,
                instance: 0x1_0000_0000 + ordinal,
            })
        };
        for (ordinal, expected) in [(3, key(3)), (2, key(2)), (1, None), (99, None)] {
            let body = [2, 0, ordinal, 0];
            let package = package(CLASS, &[OBJECT], LOT_KEYS_GROUP, &[(0x2270_6efa, 0, &body)])?;
            let objects = parse(&package, &graph)?.objects;
            assert_eq!(objects[0].sim_outfit, key(2));
            assert_eq!(objects[0].delayed_outfit, expected);
        }
        Ok(())
    }

    /// A build of OpenHood that did not read the patches of the packs saved
    /// new objects without signatures and under the class of that time.
    #[cfg(native_stubs)]
    #[test]
    fn a_saved_class_stays_when_the_catalog_names_another() -> Result<()> {
        let graph_bytes = graph_bytes();
        let graph = save_objects::parse(&graph_bytes)?;
        let world = package(CLASS, &[OBJECT], LOT_KEYS_GROUP, &[])?;
        let mut objects = parse(&world, &graph)?.objects;
        let catalog = Tgi {
            type_id: types::OBJK,
            ..CATALOG
        };
        objects[0].catalog = Some(catalog);
        for (class, kept, unchanged) in [
            (
                "Fixture.Newer",
                Some("object=000000003B9ACA01 saved=Fixture.Object catalog=Fixture.Newer"),
                0,
            ),
            (CLASS, None, 1),
        ] {
            let bytes = crate::object_factory::tests::objk(&[SCRIPT], &[("scriptClass", class)]);
            let mut writer = PackageWriter::new();
            writer.add(catalog, &bytes, false)?;
            let root = tempfile::tempdir()?;
            let path = root.path().join("catalog.package");
            std::fs::write(&path, writer.finish()?)?;
            let vfs = oh_vfs::Vfs::new(vec![oh_vfs::Source::new(path, 0)])?;

            let report =
                deferred_scripts::inspect(&objects, &graph, &world, &vfs, &Default::default());
            let lines: Vec<_> = report.kept.iter().map(ToString::to_string).collect();
            assert_eq!(lines, Vec::from_iter(kept));
            assert_eq!((report.unchanged, report.unresolved), (unchanged, 0));
            // The world does not wait for a creation that never comes.
            assert_eq!(report.outstanding(), 0);
        }
        Ok(())
    }

    /// Every slot that holds a saved object is found with the store above the
    /// game, as it once was, and below it. Prints only keys and counts.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_BOOT_SAVE, OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
    fn saved_objects_keep_their_slots_with_the_store_below_the_game() -> Result<()> {
        use std::collections::{BTreeMap, HashMap};
        let path = |name| {
            std::env::var_os(name)
                .map(std::path::PathBuf::from)
                .context(name)
        };
        let slot = crate::save_slot::IndexedSaveSlot::open(&path("OPENHOOD_BOOT_SAVE")?)?;
        let bytes = slot.active_world_objects()?;
        let saved = parse(slot.active_world(), &save_objects::parse(&bytes)?)?;
        let (game, user) = (path("OPENHOOD_GAME_DIR")?, path("OPENHOOD_USER_DIR")?);
        let install = oh_vfs::GameInstall::discover(&game)?.with_user_content(&user)?;
        let below = install.sources().to_vec();
        let above = below
            .iter()
            .map(|source| {
                let store = source
                    .path()
                    .components()
                    .any(|c| c.as_os_str() == "DCCache");
                let priority = if store { 500 } else { source.priority() };
                oh_vfs::Source::new(source.path(), priority)
            })
            .collect();
        let mounts = [oh_vfs::Vfs::new(above)?, oh_vfs::Vfs::new(below)?];

        let world = slot.active_world();
        let own: HashMap<_, _> = world.entries().iter().map(|e| (e.tgi, e)).collect();
        // The saved world comes before every package.
        let read = |vfs: &oh_vfs::Vfs, key: Tgi| -> Result<Option<Vec<u8>>> {
            if let Some(entry) = own.get(&key) {
                return Ok(Some(world.read(entry)?.into_owned()));
            }
            let row = vfs.find(&key);
            row.map(|row| Ok(vfs.read(&row)?.into_owned())).transpose()
        };
        let holders: HashMap<_, _> = saved.objects.iter().map(|o| (o.guid, o)).collect();
        let mut changed = BTreeMap::<String, usize>::new();
        let mut tables = HashMap::<Tgi, [Option<lot::SlotTable>; 2]>::new();
        let mut table = |key: Tgi| -> Result<()> {
            if let std::collections::hash_map::Entry::Vacant(entry) = tables.entry(key) {
                let [a, b] = [read(&mounts[0], key)?, read(&mounts[1], key)?];
                let parse = |b: Option<Vec<u8>>| b.map(|b| lot::parse_slot_table(&b)).transpose();
                entry.insert([parse(a)?, parse(b)?]);
            }
            Ok(())
        };
        for object in &saved.objects {
            for key in [object.slots, object.animation_rig].into_iter().flatten() {
                if read(&mounts[0], key)? != read(&mounts[1], key)? {
                    *changed.entry(key.to_string()).or_default() += 1;
                }
                if key.type_id == lot::RSLT_TYPE {
                    table(key)?;
                }
            }
        }
        let (mut held, mut unnamed, mut lost, mut moved) = (0, 0, 0, 0);
        for object in &saved.objects {
            let Some(parent) = object.transform.as_ref().and_then(|t| t.parent.as_ref()) else {
                continue;
            };
            let Some(key) = holders
                .get(&parent.object_id)
                .and_then(|holder| holder.slots)
            else {
                continue;
            };
            let Some(pair) = tables.get(&key) else {
                continue;
            };
            let [before, after] = pair.each_ref().map(|table| {
                let table = table.as_ref()?;
                let row = if parent.flags[1] == 0 {
                    table.named_slot(parent.slot_hash)
                } else {
                    table.bone_slot(parent.slot_hash)
                };
                row.map(|row| (row.bone_hash, row.matrix, row.offset))
            });
            match (before, after) {
                (Some(before), Some(after)) => {
                    held += 1;
                    moved += usize::from(before != after);
                }
                (Some(_), None) => {
                    println!(
                        "LOST {:016X} at {key} {:08X}",
                        object.guid, parent.slot_hash
                    );
                    lost += 1;
                }
                _ => unnamed += 1,
            }
        }
        for (key, count) in &changed {
            println!("CHANGED {key}: {count} objects");
        }
        println!("SAVED held {held}, moved {moved}, by a bone or absent {unnamed}, lost {lost}");
        ensure!(held > 0 && lost == 0, "saved objects lost their slots");
        Ok(())
    }

    #[test]
    fn resolves_the_task_stack_slot_to_the_saved_object() -> Result<()> {
        let graph_bytes = graph_bytes();
        let graph = save_objects::parse(&graph_bytes)?;
        let result = parse(&package(CLASS, &[OBJECT], LOT_KEYS_GROUP, &[])?, &graph)?;
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.lot_added, [GROUP]);
        assert_eq!(result.groups[0].key.instance, GROUP);
        assert_eq!(result.groups[0].data_record, 1);
        assert_eq!(result.groups[0].origin, ORIGIN);
        assert_eq!(result.groups[0].heading, HEADING);
        assert_eq!(result.objects.len(), 1);
        assert_eq!(
            result.script_bindings().collect::<Vec<_>>(),
            [SavedScriptBinding {
                guid: OBJECT,
                managed_record: 2,
                task_stack_index: 0,
            }],
        );
        let object = &result.objects[0];
        assert_eq!(object.guid, OBJECT);
        assert_eq!(object.group_id, GROUP);
        assert_eq!(object.catalog, Some(CATALOG));
        assert_eq!(object.preset, None);
        assert_eq!(object.visual, None);
        assert!(object.transform.is_none());
        assert_eq!(
            object.location,
            Some(NativeLocation {
                flags: 0,
                x: 0.0,
                z: 0.0,
                level: i32::MAX,
            })
        );
        assert_eq!(
            object.script,
            Some(SavedScriptLink {
                task_stack_index: 0,
                managed_record: 2,
                allow_catalog_class_update: true,
            })
        );
        Ok(())
    }

    /// OpenHood once saved created objects with 25 zero bytes here.
    #[test]
    #[cfg(native_stubs)]
    fn a_zero_model_box_is_loaded_as_one_to_read_again() -> Result<()> {
        let graph_bytes = graph_bytes();
        let graph = save_objects::parse(&graph_bytes)?;
        let mut body = [0; 48];
        body[10..12].copy_from_slice(&u16::MAX.to_le_bytes());
        for (state, height, expected) in [
            (
                0,
                0.,
                (u8::MAX, crate::saved_native_reader::INITIAL_MODEL_BOUNDS),
            ),
            (
                1,
                0.,
                (u8::MAX, crate::saved_native_reader::INITIAL_MODEL_BOUNDS),
            ),
            (0, 3.5, (0, [[0.; 3], [0., 3.5, 0.]])),
        ] {
            body[20] = state;
            body[37..41].copy_from_slice(&f32::to_le_bytes(height));
            let model = (0x2954_e734, 14, &body[..]);
            let package = package(CLASS, &[OBJECT], LOT_KEYS_GROUP, &[model])?;
            let objects = parse(&package, &graph)?.objects;
            let (proxy_state, corners) = expected;
            assert_eq!(
                objects[0].model_bounds,
                Some(lot::ModelBounds {
                    proxy_state,
                    corners,
                })
            );
        }
        Ok(())
    }

    #[test]
    fn one_line_names_the_saved_animations_that_stand_still() {
        let mut standing = Standing::default();
        standing.add(&[]);
        assert_eq!(standing.line(), None);
        standing.add(&["Time", "Clip"]);
        standing.add(&["Clip"]);
        assert_eq!(
            standing.line().unwrap(),
            "Some saved animations do not run on, 2 objects stand in their saved pose (2 Clip, 1 Time)"
        );
    }

    #[test]
    fn preserves_native_component_presence_from_placements() -> Result<()> {
        let graph_bytes = graph_bytes();
        let graph = save_objects::parse(&graph_bytes)?;
        let sim = (0x2270_6efa, 0, &[0, 0, 1, 0][..]);
        let physics = (0x1a8f_eb14, 1, &[0][..]);
        let physics_true = (0x1a8f_eb14, 1, &[0x80][..]);
        let legacy_physics = (0x1a8f_eb14, 0, &[][..]);
        let sacs = (0x3ae9_a8e7, 0x101, &[0, 0, 0, 0][..]);
        let mut steering_body = [0; 25];
        steering_body[0] = 1;
        let steering = (0x61bd_317c, 6, &steering_body[..]);
        let footprint = (0xc807_312a, 3, &[0; 18][..]);
        let empty_slots = (0x2ef1_e401, 0, &[1, 0][..]);
        let mut light_body = [0; 18];
        light_body[2..6].copy_from_slice(&1.5f32.to_le_bytes());
        let audio = (0x3fc4_0859, 2, &[][..]);
        let lighting = (0xda6c_50fd, 2, &light_body[..]);
        let mut model_body = [0; 48];
        model_body[10..12].copy_from_slice(&u16::MAX.to_le_bytes());
        model_body[16..20].copy_from_slice(&123u32.to_le_bytes());
        model_body[37..41].copy_from_slice(&3.5f32.to_le_bytes());
        let model = (0x2954_e734, 14, &model_body[..]);
        let visual = (0x50b3_d17c, 8, &[0, 0, 3, 0, 0, 0, 4, 0, 0, 0][..]);
        let shown = (0x50b3_d17c, 8, &[1, 0, 3, 0, 0, 0, 4, 0, 0, 0][..]);
        for (components, expected) in [
            (&[][..], (false, false, false, false)),
            (&[model, visual][..], (false, false, false, false)),
            (&[shown][..], (false, false, false, false)),
            (&[empty_slots][..], (false, false, false, false)),
            (&[sim][..], (true, false, false, false)),
            (&[physics][..], (false, true, false, false)),
            (&[physics_true][..], (false, true, false, false)),
            (&[legacy_physics][..], (false, true, false, false)),
            (&[sacs][..], (false, false, true, false)),
            (&[steering][..], (false, false, false, true)),
            (
                &[sim, physics, sacs, steering, footprint, lighting, audio][..],
                (true, true, true, true),
            ),
        ] {
            let package = package(CLASS, &[OBJECT], LOT_KEYS_GROUP, components)?;
            let objects = parse(&package, &graph)?.objects;
            let object = &objects[0];
            assert_eq!(
                object.spatial.physics_visible_for_los,
                components
                    .iter()
                    .find(|part| part.0 == physics.0)
                    .map(|part| part.1 == 0 || part.2[0] != 0)
            );
            assert_eq!(object.audio, components.contains(&audio));
            assert_eq!(
                object.model_source,
                components.contains(&model).then_some(CATALOG)
            );
            assert_eq!(
                object.model_material,
                components.contains(&model).then_some(123)
            );
            #[cfg(native_stubs)]
            assert_eq!(
                object.model_bounds,
                components.contains(&model).then_some(lot::ModelBounds {
                    proxy_state: 0,
                    corners: [[0.; 3], [0., 3.5, 0.]],
                })
            );
            assert_eq!(
                object.visual_state,
                (components.contains(&visual) || components.contains(&shown)).then_some((3, 4))
            );
            let has_visual_state = components.iter().any(|part| part.0 == visual.0);
            #[cfg(native_stubs)]
            assert_eq!(
                object.visual_state_flags,
                has_visual_state.then_some(u16::from(components.contains(&shown)))
            );
            assert_eq!(
                object.spatial.query_visible,
                components.contains(&shown) || !has_visual_state
            );
            assert_eq!(object.spatial.footprint, components.contains(&footprint));
            assert_eq!(object.spatial.slots, components.contains(&empty_slots));
            assert_eq!(
                object.spatial.steering_kind,
                u32::from(components.contains(&steering))
            );
            assert_eq!(
                object.lighting_dimmer,
                components.contains(&lighting).then_some(1.5)
            );
            assert_eq!(
                (
                    object.spatial.sim,
                    object.spatial.physics_visible_for_los.is_some(),
                    object.sacs,
                    object.spatial.steering
                ),
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn rejects_a_saved_container_with_its_own_native_objects() -> Result<()> {
        let graph_bytes = graph_bytes();
        let graph = save_objects::parse(&graph_bytes)?;
        // No table entries, one, and none but bytes after the header.
        for (count, extra) in [(0_u32, 0), (1, 0), (0, 4)] {
            let mut objn = placement_bytes(CLASS, &[OBJECT], &[]);
            let start = objn.len() as u32;
            objn.extend(b"NOBJ");
            let bodies = 28 + 8 * count;
            for word in [0x101, count, 28, 0, bodies, bodies] {
                put_word(&mut objn, word);
            }
            for _ in 0..count {
                put_word(&mut objn, 0x2860_b6d5);
                put_word(&mut objn, 0);
                objn.push(1);
            }
            objn.extend(vec![0; extra]);
            let length = objn.len() as u32 - start;
            for (at, word) in [(44, start), (48, length), (52, u32::MAX)] {
                objn[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
            let result = parse(&package_of(&objn, &key_bytes(), LOT_KEYS_GROUP)?, &graph);
            if (count, extra) == (0, 0) {
                assert_eq!(result?.objects.len(), 1);
            } else {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "saved placements have their own native objects"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn rejects_saved_layouts_the_writer_cannot_produce() -> Result<()> {
        let graph_bytes = graph_bytes();
        let graph = save_objects::parse(&graph_bytes)?;
        let refusal = |placements: &[u8], keys: &[u8]| -> Result<Option<String>> {
            let package = package_of(placements, keys, LOT_KEYS_GROUP)?;
            Ok(parse(&package, &graph)
                .err()
                .map(|error| error.root_cause().to_string()))
        };
        // The version of the last component ends the container.
        let mut location = placement_bytes(CLASS, &[OBJECT], &[]);
        let end = location.len();
        location[end - 2] = 2;
        assert_eq!(
            refusal(&location, &key_bytes())?.as_deref(),
            Some("Location version 2 cannot be saved")
        );
        // Ordinal 1 is the empty key, so no inline preset follows.
        let mut body = [0; 47];
        body[10] = 1;
        let model = placement_bytes(CLASS, &[OBJECT], &[(MODEL, 13, &body)]);
        assert_eq!(
            refusal(&model, &key_bytes())?.as_deref(),
            Some("Model version 13 cannot be saved")
        );
        // A version no record uses does not keep a save from loading.
        let mut unused = placement_bytes(CLASS, &[OBJECT], &[]);
        for word in [MODEL, 4, 13 << 16] {
            put_word(&mut unused, word);
        }
        assert_eq!(refusal(&unused, &key_bytes())?, None);
        // Version 2 of the key table lacks the byte after the version.
        let mut keys = key_bytes();
        keys[0] = 2;
        keys.remove(2);
        let error = refusal(&placement_bytes(CLASS, &[OBJECT], &[]), &keys)?;
        assert!(error.is_some_and(|error| error.contains("editable lot key table")));
        Ok(())
    }

    #[test]
    fn rejects_mismatched_managed_types_and_duplicate_stack_slots() -> Result<()> {
        let graph_bytes = graph_bytes();
        let graph = save_objects::parse(&graph_bytes)?;
        for (class, guids, key_group, expected) in [
            (
                "Fixture.Other",
                &[OBJECT][..],
                LOT_KEYS_GROUP,
                "does not match",
            ),
            (
                CLASS,
                &[OBJECT, OBJECT + 1],
                LOT_KEYS_GROUP,
                "duplicate saved task-stack slot",
            ),
            (CLASS, &[OBJECT], 0, "missing exact resource key"),
        ] {
            let error = parse(&package(class, guids, key_group, &[])?, &graph).unwrap_err();
            assert!(format!("{error:#}").contains(expected), "{error:#}");
        }
        Ok(())
    }
}
