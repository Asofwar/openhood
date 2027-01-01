//! Re-encode live placement fields, carrying forward unmodified component
//! data. Moving a placement between managers also moves its local key references.
use super::{Id, Keys, Ordinals, Reader, SourceRow, Writer, SCRIPT};
use crate::saved_native_reader::{
    component_queries::playback::save::Owner, footprints::ObjectFootprint, lot_state::trees,
    map_tag, INITIAL_MODEL_BOUNDS, RUNNING_LOCATION,
};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{
    lot::{ModelBounds, SACS_COMPONENT},
    types,
};
use oh_world::native_objects::{appearance::Appearance, NativeObjectState};
use std::collections::BTreeMap;

const TRANSFORM: u32 = 0x54cb_7ebb;
const LOCATION: u32 = 0x4619_22c8;
const MODEL: u32 = 0x2954_e734;
const VISUAL: u32 = 0x50b3_d17c;
const SLOTS: u32 = 0x2ef1_e401;
const ANIMATION: u32 = 0xee17_c6ad;
const SIM: u32 = 0x2270_6efa;
pub(super) const LIGHT: u32 = 0xda6c_50fd;
pub(super) const FOOTPRINT: u32 = 0xc807_312a;
const PHYSICS: u32 = 0x1a8f_eb14;
const TREE: u32 = 0xc602_cd31;
const STEERING: u32 = 0x61bd_317c;
const AUDIO: u32 = 0x3fc4_0859;
const EFFECT: u32 = 0x80d9_1e9e;

fn word(bytes: &[u8], offset: usize) -> Result<usize> {
    Ok(u32::from_le_bytes(
        *bytes
            .get(offset..)
            .and_then(|s| s.first_chunk())
            .context("truncated component")?,
    ) as usize)
}

fn remap(data: &mut [u8], offset: usize, source: &Ordinals, keys: &mut Keys) -> Result<Tgi> {
    let field = data
        .get_mut(offset..)
        .and_then(|s| s.first_chunk_mut::<2>())
        .context("truncated placement key")?;
    let key = *source
        .get(&u16::from_le_bytes(*field))
        .context("missing placement key")?;
    *field = keys.index(Some(key))?.to_le_bytes();
    Ok(key)
}

fn move_model(bytes: &mut [u8], source: &Ordinals, keys: &mut Keys) -> Result<()> {
    for offset in [0, 2, 4] {
        remap(bytes, offset, source, keys)?;
    }
    let count = word(bytes, 6)?;
    let mut offset = 10;
    for _ in 0..count {
        let key = remap(bytes, offset, source, keys)?;
        offset += 2;
        if matches!(key.type_id, types::TXTC | types::TXTF) {
            offset += 8 + word(bytes, offset + 4)?;
            let n = *bytes
                .get(offset)
                .context("missing inline recipe references")?;
            offset += 1 + 16 * usize::from(n);
        }
    }
    if remap(bytes, offset, source, keys)?.type_id != 0 {
        offset += 2;
        let len = word(bytes, offset + 8)?;
        if (word(bytes, offset)?, word(bytes, offset + 4)?, len) != (2, 2, 0) {
            offset += 12 + len;
            let n = *bytes.get(offset).context("missing model references")?;
            for i in 0..usize::from(n) {
                remap(bytes, offset + 1 + 2 * i, source, keys)?;
            }
        }
    }
    Ok(())
}

fn transform(obj: &NativeObjectState) -> Result<Vec<u8>> {
    let pose = obj.transform.context("missing transform")?;
    let mut data = Vec::new();
    data.extend(
        pose.position
            .into_iter()
            .chain(pose.rotation)
            .flat_map(f32::to_le_bytes),
    );
    data.extend(pose.parent.map_or(0, |p| p.guid).to_le_bytes());
    if let Some(parent) = pose.parent {
        data.extend(parent.slot_hash.to_le_bytes());
        data.extend(parent.flags);
    }
    Ok(data)
}

/// The Location component of an object as a save stores it, in version 3.
#[cfg(test)]
pub(in crate::saved_native_reader) fn written_location(
    reader: &Reader,
    guid: u64,
) -> Result<Vec<u8>> {
    let object = reader.world.handle_for_guid(guid);
    let object = object.and_then(|handle| reader.world.get(handle));
    location(reader, object.context("missing object")?, 3, &[])
}

fn location(reader: &Reader, obj: &NativeObjectState, version: u16, old: &[u8]) -> Result<Vec<u8>> {
    let location = obj.location.context("missing location")?;
    let mut data = (location.flags & !RUNNING_LOCATION).to_le_bytes().to_vec();
    data.extend(location.x.to_le_bytes());
    data.extend(location.z.to_le_bytes());
    data.extend(location.level.to_le_bytes());
    let stored = |at: usize| {
        old.get(at..at + 4)
            .map_or(0., |p| f32::from_le_bytes([p[0], p[1], p[2], p[3]]))
    };
    data.extend(
        reader
            .components
            .get(&obj.guid)
            .map_or_else(|| stored(16), |p| p.elevation)
            .to_le_bytes(),
    );
    if version == 4 {
        let angle = match reader.footprints.get(&obj.guid) {
            Some(ObjectFootprint::Saved(f)) => f.angle,
            Some(ObjectFootprint::Loaded(f)) => f.angle,
            _ => None,
        }
        .unwrap_or_else(|| stored(20));
        data.extend(angle.to_le_bytes());
    }
    Ok(data)
}

/// [`new_steering`] with the flags the component has; a version that stores
/// them is refused while they are not known.
fn created_steering(id: u64, kind: u32, version: u16) -> Result<Vec<u8>> {
    ensure!(
        (1..=6).contains(&version),
        "Steering version {version} cannot be saved"
    );
    let flags = if version >= 4 {
        crate::saved_native_reader::steering_source(id)
            .map_err(|refusal| anyhow::anyhow!("unresolved Steering flags: {}", refusal.reason()))?
    } else {
        0
    };
    Ok(new_steering(kind, flags, version))
}

/// The Steering record of a component created during play: its kind, from
/// version 5 one word, from version 4 its age and species flags, no pose.
fn new_steering(kind: u32, flags: u32, version: u16) -> Vec<u8> {
    let mut bytes = kind.to_le_bytes().to_vec();
    if version >= 5 {
        bytes.extend([0; 4]);
    }
    if version >= 4 {
        bytes.extend(flags.to_le_bytes());
    }
    if version >= 2 {
        bytes.push(0);
    }
    if version >= 3 {
        bytes.extend([0; 4]);
    }
    if version >= 6 {
        bytes.extend([0; 8]);
    }
    bytes
}

/// Whether a stored record has the layout of `version`. The containers of one
/// save differ in version, and an object can move between them.
fn steering_fits(bytes: &[u8], version: u16) -> bool {
    const POSE: usize = 28;
    let bare = new_steering(0, 0, version).len();
    bytes.len() == bare || (version >= 2 && bytes.len() == bare + POSE)
}

fn footprint(reader: &Reader, id: u64, keys: &mut Keys, old: &[u8]) -> Result<Option<Vec<u8>>> {
    let (registered, resources, states) = match reader.footprints.get(&id) {
        Some(ObjectFootprint::Saved(f)) => (f.registered, f.resources, f.states.clone()),
        Some(ObjectFootprint::Loaded(f)) => (f.registered, f.resources, f.area_states()),
        Some(ObjectFootprint::Created(resources, active)) => {
            let state =
                crate::footprints::load_created(*resources)?.context("cannot resolve footprint")?;
            (*active, *resources, state.area_states())
        }
        _ => return Ok(None),
    };
    let mut data = vec![old.first().copied().unwrap_or(0) & !1 | u8::from(registered)];
    for (key, states) in resources.into_iter().zip(states) {
        data.extend(keys.index(key)?.to_le_bytes());
        data.extend(u32::try_from(states.len())?.to_le_bytes());
        data.extend(states.into_iter().flat_map(u32::to_le_bytes));
    }
    if old.len() >= 5 {
        data.extend(&old[old.len() - 5..]);
    } else {
        data.extend([0; 5]);
    }
    Ok(Some(data))
}

fn drivers(reader: &Reader, writer: &mut Writer, id: u64, old: &[u8]) -> Result<Vec<u8>> {
    let mut handles: Vec<_> = reader
        .runtime_driver_hosts
        .iter()
        .filter_map(|(&h, &owner)| (owner == id).then_some(h))
        .collect();
    handles.sort_unstable();
    let original = reader.sacs_drivers.get(&id).map_or(&[][..], Vec::as_slice);
    let count = original.len() + handles.len();
    let columns = old.get(2).copied().unwrap_or(0);
    let (columns, start) = if columns == u8::MAX {
        (*old.get(3).context("short driver list")?, 8)
    } else {
        (columns, 4)
    };
    let mut out = old.get(..2).unwrap_or(&[0, 0]).to_vec();
    if columns == u8::MAX || count > 255 {
        out.extend([255, columns]);
        out.extend(u32::try_from(count)?.to_le_bytes());
    } else {
        out.extend([columns, count as u8]);
    }
    let width = usize::from(columns) * 4;
    for (i, ordinal) in original.iter().enumerate() {
        let p = start + (width + 4) * i;
        out.extend(old.get(p..p + width).context("missing driver metadata")?);
        out.extend(ordinal.to_le_bytes());
    }
    for handle in handles {
        let index = writer
            .snapshot(reader, Id::Runtime(handle))
            .context("missing runtime driver")?;
        out.resize(out.len() + width, 0);
        out.extend(index.to_le_bytes());
    }
    Ok(out)
}

/// The state byte and the box a placement stores for a Model component.
fn model_box(obj: &NativeObjectState, look: Appearance) -> Vec<u8> {
    let bounds = look.saved_model_bounds.unwrap_or_else(|| {
        // Saved Sims have no model key and the initial box.
        let visual = obj.visual.filter(|_| !obj.spatial.sim);
        let source = look.bounds_source.or(visual);
        match map_tag::model_bounds(source) {
            Ok(corners) => ModelBounds {
                proxy_state: map_tag::model_state(source),
                corners,
            },
            // The state makes the scene entry read the unreadable box again.
            Err(_) => ModelBounds {
                proxy_state: u8::MAX,
                corners: INITIAL_MODEL_BOUNDS,
            },
        }
    });
    let mut data = vec![bounds.proxy_state];
    data.extend(
        bounds
            .corners
            .as_flattened()
            .iter()
            .flat_map(|value| value.to_le_bytes()),
    );
    data
}

fn model(
    reader: &Reader,
    obj: &NativeObjectState,
    keys: &mut Keys,
    version: u16,
    look: Appearance,
) -> Result<Vec<u8>> {
    let extra = reader
        .components
        .get(&obj.guid)
        .and_then(|p| p.transfer.as_deref());
    let mut data = keys.index(look.model_source)?.to_le_bytes().to_vec();
    for key in extra.map_or([None, None], |x| x.auxiliary) {
        data.extend(keys.index(key)?.to_le_bytes());
    }
    let recipes = extra.map_or(&[][..], |x| x.compositors.as_slice());
    data.extend(u32::try_from(recipes.len())?.to_le_bytes());
    for &key in recipes {
        data.extend(keys.index(Some(key))?.to_le_bytes());
        if matches!(key.type_id, types::TXTC | types::TXTF) {
            data.extend(
                extra
                    .and_then(|x| x.inline.get(&key))
                    .with_context(|| format!("unavailable model recipe {key}"))?,
            );
        }
    }
    let design = extra.and_then(|x| x.design);
    data.extend(keys.index(design)?.to_le_bytes());
    if let Some(key) = design {
        let bytes = extra
            .and_then(|x| x.inline.get(&key))
            .with_context(|| format!("unavailable model design {key}"))?;
        let (body, references) = crate::design::inline_design(bytes)?;
        ensure!(
            body.len() == 12 + word(&body, 8)?,
            "invalid inline model design"
        );
        data.extend_from_slice(&body);
        if (word(&body, 0)?, word(&body, 4)?, body.len()) != (2, 2, 12) {
            data.push(u8::try_from(references.len())?);
            for key in references {
                data.extend(keys.index(Some(key))?.to_le_bytes());
            }
        }
    }
    data.extend(extra.map_or(0, |e| e.model_flags).to_le_bytes());
    data.extend(look.material.unwrap_or_default().to_le_bytes());
    data.extend(model_box(obj, look));
    data.resize(data.len() + if version == 14 { 3 } else { 4 }, 0);
    Ok(data)
}

/// Writes the plants of a tree as they stand now after the key and the object
/// of its row. An owner without plants keeps the row it has.
fn stand(reader: &Reader, id: u64, row: &mut Vec<u8>) -> Result<()> {
    const HEAD: usize = 6;
    let plants = trees::standing(reader, id).unwrap_or_default();
    if plants.is_empty() && row.len() > HEAD {
        return Ok(());
    }
    row.truncate(HEAD);
    row.extend(u32::try_from(plants.len())?.to_le_bytes());
    for (columns, size) in &plants {
        let values = columns.iter().flatten().chain([size]);
        row.extend(values.copied().flat_map(f32::to_le_bytes));
    }
    Ok(())
}

fn script(class: &str, allow_update: bool) -> Result<Vec<u8>> {
    let mut data = 6u32.to_le_bytes().to_vec();
    data.extend(u32::try_from(class.len())?.to_le_bytes());
    data.extend(class.as_bytes());
    data.push(u8::from(allow_update));
    data.extend([0; 8]);
    Ok(data)
}

/// The class in the data of a Script component from [`script`].
pub(super) fn script_class(data: &[u8]) -> Option<&str> {
    let (length, name) = data.get(4..)?.split_first_chunk::<4>()?;
    std::str::from_utf8(name.get(..u32::from_le_bytes(*length) as usize)?).ok()
}

pub(super) fn encode(
    reader: &Reader,
    writer: &mut Writer,
    obj: &NativeObjectState,
    original: Option<SourceRow>,
    keys: &mut Keys,
    versions: &BTreeMap<u32, u16>,
) -> Result<Vec<(u32, Vec<u8>)>> {
    let id = obj.guid;
    let live = reader.components.get(&id);
    let look = reader.world.inventory_appearance(id);
    let dynamic = reader.dynamic.get(&id);
    let original = original.unwrap_or_else(|| SourceRow {
        product: None,
        alternate: None,
        keys: keys.input.clone(),
        parts: Vec::new(),
        script: None,
        sequence: 0,
    });
    let moved = !std::sync::Arc::ptr_eq(&original.keys, &keys.input);
    let mut parts = original.parts;
    let class = dynamic
        .and_then(|d| {
            d.script
                .as_ref()
                .map(|s| (s.class_name.as_ref(), s.allow_catalog_class_update))
        })
        .or_else(|| {
            // An installed world can name a script that the game does not create.
            let script = original.script.as_ref();
            script
                .filter(|_| obj.managed_record.is_some())
                .map(|(name, update)| (name.as_str(), *update))
        })
        .filter(|_| !reader.disabled_scripts.contains(&id));
    let add = [
        (TRANSFORM, obj.transform.is_some()),
        (LOCATION, obj.location.is_some()),
        (MODEL, obj.spatial.model),
        (ANIMATION, live.is_some_and(|x| x.has_animation_component())),
        (SCRIPT, class.is_some()),
        (
            SIM,
            obj.spatial.sim || live.is_some_and(|p| p.sim_outfit.is_some()),
        ),
        (SLOTS, obj.has_slots()),
        (SACS_COMPONENT, obj.sacs),
        (FOOTPRINT, obj.spatial.footprint),
        (VISUAL, look.is_some_and(|s| s.visual.is_some())),
        (PHYSICS, obj.spatial.physics_visible_for_los.is_some()),
        (AUDIO, obj.audio),
        (STEERING, obj.spatial.steering),
        (EFFECT, obj.spatial.effect),
        (TREE, obj.spatial.tree),
        (LIGHT, obj.lighting_dimmer.is_some()),
    ];
    for (kind, needed) in add {
        if needed && !parts.iter().any(|(tag, _)| *tag == kind) {
            parts.push((kind, Vec::new()));
        }
    }
    if class.is_none() {
        parts.retain(|(tag, _)| *tag != SCRIPT);
    }
    for (kind, bytes) in &mut parts {
        let version = *versions
            .get(kind)
            .context("unsupported placement manager")?;
        crate::saved_world_objects::require_saved_component(*kind, version)?;
        match *kind {
            SCRIPT => {
                let (name, update) = class.context("script has no class")?;
                *bytes = script(
                    live.and_then(|p| p.script_class.as_deref()).unwrap_or(name),
                    update,
                )?;
            }
            TRANSFORM => *bytes = transform(obj)?,
            LOCATION => *bytes = location(reader, obj, version, bytes)?,
            SLOTS => *bytes = keys.index(obj.slot_resource)?.to_le_bytes().to_vec(),
            SIM => {
                if let Some(current) = live.and_then(|p| p.sim_outfit) {
                    *bytes = keys.index(current)?.to_le_bytes().to_vec();
                    bytes.extend(
                        keys.index(live.and_then(|p| p.delayed_outfit))?
                            .to_le_bytes(),
                    );
                } else if moved {
                    for at in [0, 2] {
                        remap(bytes, at, &original.keys, keys)?;
                    }
                } else if bytes.is_empty() {
                    let empty = keys.index(None)?.to_le_bytes();
                    bytes.extend(empty);
                    bytes.extend(empty);
                }
            }
            MODEL => {
                if bytes.is_empty()
                    || live
                        .and_then(|p| p.transfer.as_deref())
                        .is_some_and(|extra| extra.design_dirty)
                {
                    let mut updated = model(
                        reader,
                        obj,
                        keys,
                        version,
                        look.context("missing model state")?,
                    )?;
                    let trailing = if version == 14 { 3 } else { 4 };
                    if bytes.len() >= trailing {
                        let start = updated.len() - trailing;
                        updated[start..].copy_from_slice(&bytes[bytes.len() - trailing..]);
                    }
                    *bytes = updated;
                } else {
                    if moved {
                        move_model(bytes, &original.keys, keys)?;
                    }
                    if let Some(look) = look {
                        if let Some(source) = look.model_source {
                            bytes[..2].copy_from_slice(&keys.index(Some(source))?.to_le_bytes());
                        }
                        if let Some(material) = look.material {
                            let at = bytes
                                .len()
                                .checked_sub(if version == 14 { 32 } else { 33 })
                                .context("truncated model")?;
                            bytes[at..at + 4].copy_from_slice(&material.to_le_bytes());
                            // Without a source the stored box is still the current one.
                            if look.bounds_source.is_some() {
                                bytes[at + 4..at + 29].copy_from_slice(&model_box(obj, look));
                            }
                        }
                    }
                }
            }
            VISUAL => {
                if let Some(visual) = look.and_then(|v| v.visual) {
                    *bytes = (visual.inventory_flags() as u16).to_le_bytes().to_vec();
                    bytes.extend(visual.geometry.to_le_bytes());
                    bytes.extend(visual.argb.to_le_bytes());
                }
            }
            LIGHT => {
                if bytes.is_empty() {
                    let lite = dynamic.and_then(|d| d.lite);
                    bytes.extend(keys.index(lite)?.to_le_bytes());
                } else if moved {
                    remap(bytes, 0, &original.keys, keys)?;
                }
                if let Some(value) = obj.lighting_dimmer {
                    let color = reader.world.light_color(id).unwrap_or([-1.; 3]);
                    let values = [value, color[0], color[1], color[2]];
                    bytes.truncate(2);
                    bytes.extend(values.into_iter().flat_map(f32::to_le_bytes));
                }
            }
            ANIMATION => {
                if bytes.is_empty() {
                    bytes.extend(
                        keys.index(reader.animation_rigs.get(&id).map(|&(rig, _)| rig))?
                            .to_le_bytes(),
                    );
                    bytes.push(0);
                } else if moved {
                    remap(bytes, 0, &original.keys, keys)?;
                }
                if let Some(tracks) = live.and_then(|p| p.tracks()) {
                    let owner = Owner {
                        guid: id,
                        sim: obj.spatial.sim,
                        clock: reader.time_controllers.contains_key(&id),
                    };
                    match tracks.written(owner, bytes, &mut writer.lost_motion) {
                        Ok(Some(record)) => *bytes = record,
                        Ok(None) => {}
                        // The record of the save goes over as it is.
                        Err(_) => *writer.lost_motion.entry("an unread record").or_default() += 1,
                    }
                }
            }
            PHYSICS if version == 1 => {
                *bytes = vec![u8::from(
                    obj.spatial.physics_visible_for_los.unwrap_or(false),
                )]
            }
            FOOTPRINT => {
                ensure!(version == 3, "unavailable footprint format");
                if let Some(data) = footprint(reader, id, keys, bytes)? {
                    *bytes = data;
                } else {
                    ensure!(!bytes.is_empty(), "no footprint state");
                    if moved {
                        let secondary = 7 + word(bytes, 3)? * 4;
                        for at in [1, secondary] {
                            remap(bytes, at, &original.keys, keys)?;
                        }
                    }
                }
            }
            SACS_COMPONENT => {
                ensure!(version == 0x101, "unavailable SACS format");
                *bytes = drivers(reader, writer, id, bytes)?;
            }
            STEERING => {
                if !steering_fits(bytes, version) {
                    *bytes = created_steering(id, obj.spatial.steering_kind, version)?;
                }
            }
            TREE if bytes.is_empty() => {
                let extra = live
                    .and_then(|p| p.transfer.as_deref())
                    .context("tree data not mounted")?;
                let tree = live.and_then(|p| p.tree.as_deref());
                let model = tree.map(|tree| Tgi {
                    type_id: oh_formats::speedtree::SPT,
                    ..tree.key
                });
                ensure!(
                    model.is_some() || extra.plants.is_empty(),
                    "unavailable tree model"
                );
                bytes.extend(keys.index(model)?.to_le_bytes());
                bytes.extend((id as u32).to_le_bytes());
                stand(reader, id, bytes)?;
            }
            EFFECT if bytes.is_empty() => {
                bytes.extend(keys.index(None)?.to_le_bytes());
                bytes.extend(0u32.to_be_bytes());
            }
            TREE | EFFECT => {
                if moved {
                    remap(bytes, 0, &original.keys, keys)?;
                }
                if *kind == TREE {
                    stand(reader, id, bytes)?;
                }
            }
            _ => {}
        }
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use crate::resources::SteeringRefusal;
    use crate::saved_native_reader as reader;
    use oh_world::native_objects::NativeObjectState;

    #[test]
    fn a_created_boat_is_written_with_the_row_its_rig_found() {
        let _world = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let rig = oh_dbpf::Tgi {
            type_id: oh_formats::types::RIG,
            group: 0,
            instance: 7,
        };
        const BOAT: u64 = 0xb0a7;
        reader::set_steering_flags(BOAT, Some(rig), |_| Ok(0xe20));
        let record = super::created_steering(BOAT, 1, 6).unwrap();
        assert_eq!(record[8..12], 0xe20u32.to_le_bytes());
        // An unsettled row stops the write, except where no flags are stored.
        reader::set_steering_flags(BOAT, Some(rig), |_| Err(SteeringRefusal::SharedRig));
        let error = super::created_steering(BOAT, 1, 6).unwrap_err();
        assert!(format!("{error:#}").contains("shared_rig"), "{error:#}");
        assert_eq!(
            super::created_steering(BOAT, 1, 2).unwrap(),
            [1, 0, 0, 0, 0]
        );
        reader::forget_sim_flags(BOAT);
        assert_eq!(super::created_steering(BOAT, 1, 6).unwrap()[8..12], [0; 4]);
    }

    /// A record has no length, so a short one would shift the next object.
    #[test]
    fn a_created_steering_of_every_version_is_read_back_to_its_end() -> anyhow::Result<()> {
        use oh_formats::{lot, types};
        let _world = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        const BOAT: u64 = 0xb0a8;
        let rig = oh_dbpf::Tgi {
            type_id: types::RIG,
            group: 0,
            instance: 8,
        };
        reader::set_steering_flags(BOAT, Some(rig), |_| Ok(0xe20));
        for version in 1_u16..=6 {
            let steering = super::created_steering(BOAT, 1, version)?;
            let mut records = Vec::new();
            for (id, kinds) in [(1_u64, &[super::STEERING][..]), (2, &[])] {
                records.extend(id.to_le_bytes());
                records.extend(10_u32.to_le_bytes());
                records.extend((kinds.len() as u32).to_le_bytes());
                records.extend(kinds.iter().flat_map(|kind| kind.to_le_bytes()));
                records.extend([0; 6]);
                if !kinds.is_empty() {
                    records.extend(&steering);
                }
            }
            records.extend([0; 4]);
            let header = [
                20,
                1,
                types::OBJK,
                0,
                1,
                types::VPXY,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
            ];
            let mut bytes: Vec<u8> = header.iter().flat_map(|v| v.to_le_bytes()).collect();
            for word in [records.len() as u32, 2] {
                bytes.extend(word.to_le_bytes());
            }
            bytes.extend(records);
            for word in [super::STEERING, 4, u32::from(version) << 16] {
                bytes.extend(word.to_le_bytes());
            }
            let keys = lot::KeyTable {
                keys: Default::default(),
                tail: &[],
            };
            let mut found = Vec::new();
            lot::parse_placements(&bytes)?.read_records(&keys, |row| {
                found.push((row.prefix.id, row.steering_kind, row.steering_flags));
            })?;
            let flags = (version >= 4).then_some(0xe20);
            assert_eq!(
                found,
                [(1, Some(1), flags), (2, None, None)],
                "version {version}"
            );
            // Kept as stored, with a pose too; another version is written anew.
            for stored in 1..=6 {
                let bare = super::new_steering(1, 0, stored);
                assert_eq!(super::steering_fits(&bare, version), stored == version);
                let posed = [bare, vec![0; 28]].concat();
                assert_eq!(
                    super::steering_fits(&posed, version),
                    stored == version && version >= 2
                );
            }
        }
        reader::forget_sim_flags(BOAT);
        let error = super::created_steering(BOAT, 1, 0).unwrap_err();
        assert_eq!(error.to_string(), "Steering version 0 cannot be saved");
        Ok(())
    }

    /// A placement stores the box the Model component holds now.
    #[test]
    fn a_model_is_written_with_the_box_of_its_current_model() -> anyhow::Result<()> {
        use oh_formats::{lot, types};
        use oh_world::native_objects::{appearance::Appearance, *};
        let _world = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = |type_id, instance| oh_dbpf::Tgi {
            type_id,
            group: 0,
            instance,
        };
        let catalog = key(types::VPXY, 0x73_0002);
        let other = key(types::VPXY, 0x73_0003);
        let boxes = [
            [[-1., 0., -2.], [1., 3., 2.]],
            [[-4., 0., -5.], [4., 6., 5.]],
        ];
        reader::sight::bridge::remember_bounds(catalog, boxes[0]);
        reader::sight::bridge::remember_bounds(other, boxes[1]);
        // Two proxies in the save: one with a state word, one without a box.
        let marked = key(types::VPXY, 0x84_0004);
        let broken = key(types::VPXY, 0x84_0005);
        let mut proxy = b"VPXY".to_vec();
        proxy.extend([4_u32, 35, 0].into_iter().flat_map(u32::to_le_bytes));
        proxy.extend([0, 2]);
        proxy.extend(
            boxes[0]
                .as_flattened()
                .iter()
                .flat_map(|v: &f32| v.to_le_bytes()),
        );
        proxy.extend(1_u32.to_le_bytes());
        proxy.push(0);
        let mut package = oh_dbpf::PackageWriter::new();
        package.add(marked, &proxy, false)?;
        package.add(broken, b"VPXY", false)?;
        let _resources = crate::save_resource_scope::mount_saved_world(
            oh_dbpf::Package::from_bytes(package.finish()?)?.into(),
            None,
            None,
        )?;
        let saved = lot::ModelBounds {
            proxy_state: 7,
            corners: [[-9.; 3], [9.; 3]],
        };
        const NEW: u64 = 1;
        const NAMED: u64 = 2;
        const KEPT: u64 = 3;
        const CHANGED: u64 = 4;
        const SIM: u64 = 5;
        const MARKED: u64 = 6;
        const BROKEN: u64 = 7;
        let ids = [NEW, NAMED, KEPT, CHANGED, SIM, MARKED, BROKEN];
        let mut world = NativeObjects::from_saved(ids.map(|guid| NativeObjectState {
            guid,
            group: 1,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: NativeSpatialComponents {
                model: true,
                sim: guid == SIM,
                ..Default::default()
            },
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: Some(catalog),
            slot_resource: None,
            managed_record: None,
            transform: None,
            location: None,
        }))?;
        for guid in ids {
            world.restore_appearance(
                guid,
                Appearance {
                    bounds_source: match guid {
                        NAMED | CHANGED => Some(other),
                        MARKED => Some(marked),
                        BROKEN => Some(broken),
                        _ => None,
                    },
                    saved_model_bounds: (guid == KEPT).then_some(saved),
                    ..Appearance::from_saved(Some(0), None)
                },
            );
        }
        let _mounted = reader::SavedNativeReader::mount(
            world,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let readers = reader::READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        // Material, state and corners. Three or four bytes follow.
        let tail = |state: u8, corners: [[f32; 3]; 2]| {
            let mut bytes = vec![0; 4];
            bytes.push(state);
            bytes.extend(corners.as_flattened().iter().flat_map(|v| v.to_le_bytes()));
            bytes
        };
        for (version, trailing, (guid, expected)) in [
            (NEW, tail(0, boxes[0])),
            (NAMED, tail(0, boxes[1])),
            (KEPT, tail(7, saved.corners)),
            (CHANGED, tail(0, boxes[1])),
            (SIM, tail(0, reader::INITIAL_MODEL_BOUNDS)),
            (MARKED, tail(1, boxes[0])),
            (BROKEN, tail(u8::MAX, reader::INITIAL_MODEL_BOUNDS)),
        ]
        .into_iter()
        .flat_map(|case| [(14, 3, case.clone()), (16, 4, case)])
        {
            let versions = [(super::MODEL, version), (super::SIM, 1)].into();
            let mut keys = super::super::Keys::new(
                &[],
                lot::KeyTable {
                    keys: Default::default(),
                    tail: &[],
                },
            );
            // Three keys, no presets, no design and no flags before the tail.
            let original = matches!(guid, KEPT | CHANGED).then(|| super::SourceRow {
                product: None,
                alternate: None,
                keys: keys.input.clone(),
                parts: vec![(
                    super::MODEL,
                    [vec![0; 16], tail(7, saved.corners), vec![0; trailing]].concat(),
                )],
                script: None,
                sequence: 0,
            });
            let object = reader
                .world
                .get(reader.world.handle_for_guid(guid).unwrap())
                .unwrap();
            let parts = super::encode(
                reader,
                &mut super::Writer::default(),
                object,
                original,
                &mut keys,
                &versions,
            )?;
            let (_, model) = parts
                .iter()
                .find(|(kind, _)| *kind == super::MODEL)
                .unwrap();
            let end = model.len() - trailing;
            assert_eq!(model[end - 29..end], expected, "object {guid} {version}");
        }
        // Containers can list a version no record used before.
        let object = reader
            .world
            .get(reader.world.handle_for_guid(NEW).unwrap())
            .unwrap();
        for (kind, version, expected) in [
            (super::MODEL, 13, "Model version 13 cannot be saved"),
            (super::LOCATION, 2, "Location version 2 cannot be saved"),
        ] {
            let mut keys = super::super::Keys::new(
                &[],
                lot::KeyTable {
                    keys: Default::default(),
                    tail: &[],
                },
            );
            let row = super::SourceRow {
                product: None,
                alternate: None,
                keys: keys.input.clone(),
                parts: vec![(kind, vec![0; 47])],
                script: None,
                sequence: 0,
            };
            let versions = [(super::MODEL, 16), (kind, version)].into();
            let error = super::encode(
                reader,
                &mut super::Writer::default(),
                object,
                Some(row),
                &mut keys,
                &versions,
            )
            .unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
        Ok(())
    }

    #[test]
    fn a_created_tree_is_written_with_the_key_of_its_model() -> anyhow::Result<()> {
        use oh_formats::lot::{self, PlantGroup, PlantInstance};
        use oh_world::native_objects::{NativeObjects, NativeSpatialComponents};
        let _guard = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let model = oh_dbpf::Tgi {
            type_id: oh_formats::speedtree::SPT,
            group: 2,
            instance: 5,
        };
        let columns = [[1., 0., 0., 0.]; 4];
        let group = PlantGroup {
            model,
            object_id_low: 9,
            instances: vec![PlantInstance {
                columns,
                instance_factor: 0.5,
            }],
        };
        let mut readers = reader::READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let live = reader.components.entry(9).or_default();
        live.tree = Some(Box::new(reader::route_candidates::Tree::from_group(&group)));
        live.transfer = Some(Box::new(reader::inventory::Extras {
            plants: vec![(columns, 0.5)],
            ..Default::default()
        }));
        let object = NativeObjectState {
            guid: 9,
            spatial: NativeSpatialComponents {
                tree: true,
                ..Default::default()
            },
            ..empty_object()
        };
        let mut keys = super::super::Keys::new(
            &[],
            lot::KeyTable {
                keys: Default::default(),
                tail: &[],
            },
        );
        let parts = super::encode(
            reader,
            &mut super::Writer::default(),
            &object,
            None,
            &mut keys,
            &[(super::TREE, 0)].into(),
        )?;
        let (_, tree) = parts.iter().find(|(kind, _)| *kind == super::TREE).unwrap();
        assert_eq!(tree[..2], keys.index(Some(model))?.to_le_bytes());
        assert_ne!(keys.index(Some(model))?, keys.index(None)?);

        // Plants without a model would be lost with the save.
        reader.components.get_mut(&9).unwrap().tree = None;
        let lost = super::encode(
            reader,
            &mut super::Writer::default(),
            &object,
            None,
            &mut keys,
            &[(super::TREE, 0)].into(),
        );
        assert_eq!(lost.unwrap_err().to_string(), "unavailable tree model");
        Ok(())
    }

    /// A lamp bought in play stores its light resource, brightness and colour,
    /// and one of the save the colour a script gave it since.
    #[test]
    fn a_lamp_is_written_with_its_resource_brightness_and_colour() -> anyhow::Result<()> {
        use oh_formats::lot;
        use oh_world::native_objects::{appearance::Appearance, NativeObjects};
        let _guard = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lite = |instance| oh_dbpf::Tgi {
            type_id: 0x03b4_c61d,
            group: 0,
            instance,
        };
        const SAVED: u64 = 1;
        let mut world = NativeObjects::from_saved([NativeObjectState {
            lighting_dimmer: Some(1.),
            ..empty_object()
        }])?;
        world.set_light_color(SAVED, [0.5; 3]);
        let _mounted = reader::SavedNativeReader::mount(
            world,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let model = reader::CatalogModel {
            visual: None,
            slots: None,
            footprint: None,
            has_transform: false,
            appearance: Appearance::from_catalog(false, false),
            steering: None,
            lighting: Some(true),
        };
        let bought = reader::stage_catalog_object(lite(1), model, Default::default())?;
        let receivers = reader::scene_entry::Receivers {
            realtime: false,
            sim_pose: false,
            physics: false,
            audio: false,
            effect: false,
            tree: false,
            allow_hiding: true,
            model_flags: 0,
            lite: Some(lite(9)),
            stays_afar: false,
        };
        reader::scene_entry::configure(bought, receivers)?;
        let table = |keys| lot::KeyTable { keys, tail: &[] };
        let written = |guid, original: Option<Vec<u8>>| -> anyhow::Result<_> {
            let readers = reader::READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let object = reader.world.handle_for_guid(guid);
            let object = object.and_then(|handle| reader.world.get(handle)).unwrap();
            // The saved lamp comes from a container with a table of its own.
            let source = std::sync::Arc::new([(3, lite(8))].into());
            let original = original.map(|bytes| super::SourceRow {
                product: None,
                alternate: None,
                keys: source,
                parts: vec![(super::LIGHT, bytes)],
                script: None,
                sequence: 0,
            });
            let mut keys = super::Keys::new(&[], table([(0, lite(1))].into()));
            let versions = [(super::LIGHT, 2), (super::LOCATION, 4)].into();
            let mut writer = super::Writer::default();
            let parts = super::encode(reader, &mut writer, object, original, &mut keys, &versions)?;
            let part = parts.into_iter().find(|(kind, _)| *kind == super::LIGHT);
            let bytes = part.map(|(_, bytes)| bytes).unwrap_or_default();
            let word = |at| f32::from_le_bytes(std::array::from_fn(|i| bytes[at + i]));
            anyhow::ensure!(bytes.len() == 18, "{} bytes", bytes.len());
            let ordinal = u16::from_le_bytes([bytes[0], bytes[1]]);
            let key = keys.by_key.iter().find(|(_, id)| **id == ordinal);
            Ok((*key.unwrap().0, [2, 6, 10, 14].map(word)))
        };
        // Without a colour from a script the light resource names it.
        assert_eq!(written(bought.guid, None)?, (lite(9), [1., -1., -1., -1.]));
        reader::set_light_color(bought.guid, 1., 0.25, 0.);
        reader::set_light_dimmer(bought.guid, 0.5);
        assert_eq!(written(bought.guid, None)?, (lite(9), [0.5, 1., 0.25, 0.]));

        let mut stored = vec![3, 0];
        stored.extend(
            [1_f32, 0.5, 0.5, 0.5]
                .into_iter()
                .flat_map(f32::to_le_bytes),
        );
        let saved = || written(SAVED, Some(stored.clone()));
        assert_eq!(saved()?, (lite(8), [1., 0.5, 0.5, 0.5]));
        reader::set_light_color(SAVED, 0., 0.25, 1.);
        assert_eq!(saved()?, (lite(8), [1., 0., 0.25, 1.]));
        Ok(())
    }

    /// The rows of a tree hold where its plants stand when the game is saved,
    /// not where they stood when it was loaded or bought.
    #[test]
    fn a_tree_is_written_where_it_stands() -> anyhow::Result<()> {
        use oh_formats::lot::KeyTable;
        use oh_world::native_objects::{NativeObjects, NativeSpatialComponents, NativeTransform};
        let _guard = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let object = NativeObjectState {
            guid: 9,
            spatial: NativeSpatialComponents {
                tree: true,
                ..Default::default()
            },
            transform: Some(NativeTransform {
                position: [4., 1., 5.],
                rotation: [0., 0., 0., 1.],
                parent: None,
            }),
            destination_frame: Some(Default::default()),
            ..empty_object()
        };
        let _mounted = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([object.clone()])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let model = oh_dbpf::Tgi {
            type_id: oh_formats::speedtree::SPT,
            group: 2,
            instance: 5,
        };
        let stand = |x: f32| {
            let axis = |i| std::array::from_fn(|j| f32::from(u8::from(i == j)));
            [axis(0), axis(1), axis(2), [x, 1., 5., 1.]]
        };
        // The row of a file, with a key that this test does not look at.
        let row = |plants: &[(f32, f32)]| {
            let mut row = vec![7, 0, 9, 0, 0, 0];
            row.extend((plants.len() as u32).to_le_bytes());
            for &(x, size) in plants {
                let values = stand(x).into_iter().flatten().chain([size]);
                row.extend(values.flat_map(f32::to_le_bytes));
            }
            row
        };
        let mut readers = reader::READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let mut written = |plants: &[(f32, f32)], old: Option<Vec<u8>>| {
            let live = reader.components.entry(9).or_default();
            live.transfer = Some(Box::new(reader::inventory::Extras {
                plants: plants.iter().map(|&(x, size)| (stand(x), size)).collect(),
                ..Default::default()
            }));
            let group = oh_formats::lot::PlantGroup {
                model,
                object_id_low: 9,
                instances: vec![],
            };
            live.tree = Some(Box::new(reader::route_candidates::Tree::from_group(&group)));
            let table = KeyTable {
                keys: Default::default(),
                tail: &[],
            };
            let mut keys = super::super::Keys::new(&[], table);
            let original = old.map(|bytes| super::SourceRow {
                product: None,
                alternate: None,
                keys: keys.input.clone(),
                parts: vec![(super::TREE, bytes)],
                script: None,
                sequence: 0,
            });
            let versions = [(super::TREE, 0), (super::TRANSFORM, 0)].into();
            let mut writer = super::Writer::default();
            let parts =
                super::encode(reader, &mut writer, &object, original, &mut keys, &versions)?;
            let tree = parts.into_iter().find(|(kind, _)| *kind == super::TREE);
            anyhow::Ok(tree.unwrap().1)
        };

        let bought = written(&[(0., 0.5)], None)?;
        assert_eq!(bought[2..], row(&[(4., 0.5)])[2..]);
        // The two plants of a saved tree move together.
        let moved = written(&[(1., 0.5), (3., 2.)], Some(row(&[(1., 0.5), (3., 2.)])))?;
        assert_eq!(moved, row(&[(4., 0.5), (6., 2.)]));
        // Another tree joined this one, which stays where it was.
        let joined = written(&[(4., 0.5), (8., 1.)], Some(row(&[(4., 0.5)])))?;
        assert_eq!(joined, row(&[(4., 0.5), (8., 1.)]));
        // The axes of an owner that did not move round differently.
        let kept = [(4.0001, 0.5)];
        assert_eq!(written(&kept, Some(row(&kept)))?, row(&kept));
        // A row without plants or with ones that cannot be read stays.
        assert_eq!(written(&[], Some(row(&[(4., 1.)])))?, row(&[(4., 1.)]));
        Ok(())
    }

    fn empty_object() -> NativeObjectState {
        NativeObjectState {
            guid: 1,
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
        }
    }

    /// Saving carries a component over, whatever its controllers are. Only the
    /// key of the rig follows the table of the lot.
    #[test]
    fn a_saved_animation_is_written_back_as_it_was() -> anyhow::Result<()> {
        use oh_formats::lot::{self, animation::AnimationState};
        use oh_world::native_objects::NativeObjects;
        let _guard = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let readers = reader::READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let object = empty_object();
        let rig = oh_dbpf::Tgi {
            type_id: oh_formats::types::RIG,
            group: 0,
            instance: 5,
        };
        // One track: a pet in mid-jump around turning wheels. The first word
        // of the wheels is one the game never writes.
        let mut saved = vec![3, 0, 1];
        for word in [1, 1, 10_000, 1, 0x0ba1_85df, 1, 0] {
            saved.extend(u32::to_le_bytes(word));
        }
        saved.push(0);
        for word in [1, 1, 0x060c_aeef, 1, 0] {
            saved.extend(u32::to_le_bytes(word));
        }
        saved.push(0);
        for word in [9, 1, 7, 8, 9] {
            saved.extend(u32::to_le_bytes(word));
        }
        AnimationState::parse(&saved)?;
        for moved in [false, true] {
            let ordinals: super::Ordinals = [(3, rig)].into();
            let table = |keys| lot::KeyTable { keys, tail: &[] };
            let mut keys = super::Keys::new(&[], table(ordinals.clone()));
            let mut source = keys.input.clone();
            if moved {
                keys = super::Keys::new(&[], table(Default::default()));
                source = std::sync::Arc::new(ordinals);
            }
            let parts = super::encode(
                reader,
                &mut super::Writer::default(),
                &object,
                Some(super::SourceRow {
                    product: None,
                    alternate: None,
                    keys: source,
                    parts: vec![(super::ANIMATION, saved.clone())],
                    script: None,
                    sequence: 0,
                }),
                &mut keys,
                &[(super::ANIMATION, 7)].into(),
            )?;
            let mut expected = saved.clone();
            expected[..2].copy_from_slice(&keys.index(Some(rig))?.to_le_bytes());
            assert_eq!(expected == saved, !moved);
            assert_eq!(parts, [(super::ANIMATION, expected)]);
        }
        Ok(())
    }

    /// The record of an object without Animation gets none, and one that lists
    /// it without a rig or a state is not touched. Only a component that the
    /// catalog of a refreshed object added is new to the record.
    #[test]
    fn a_saved_object_keeps_its_answer_about_animation() -> anyhow::Result<()> {
        use crate::saved_world_objects::{tests::recorded, AnimationComponent};
        use oh_formats::lot;
        use oh_world::native_objects::{NativeObjectState, NativeObjects, NativeSpatialComponents};
        let _guard = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let object = NativeObjectState {
            guid: 1,
            group: 1,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: NativeSpatialComponents::default(),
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
        let empty: &[u8] = &[1, 0, 0];
        let listed = recorded(&[(super::ANIMATION, 7, empty)])?;
        let absent = crate::saved_world_objects::SavedWorldObject {
            animation: AnimationComponent::Absent,
            ..recorded(&[])?
        };
        let added = crate::saved_world_objects::SavedWorldObject {
            animation: AnimationComponent::Present,
            ..recorded(&[])?
        };
        for (saved, record, written) in [
            (listed, Some(empty), true),
            (absent, None, false),
            (added, None, true),
        ] {
            let mut readers = reader::READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let components = reader::component_queries::SavedComponents::from_saved(&saved);
            reader.components.insert(1, components);
            let table = lot::KeyTable {
                keys: Default::default(),
                tail: &[],
            };
            let mut keys = super::Keys::new(&[], table);
            let source = super::SourceRow {
                product: None,
                alternate: None,
                keys: keys.input.clone(),
                parts: record
                    .map(|bytes| (super::ANIMATION, bytes.to_vec()))
                    .into_iter()
                    .collect(),
                script: None,
                sequence: 0,
            };
            let parts = super::encode(
                reader,
                &mut super::Writer::default(),
                &object,
                Some(source),
                &mut keys,
                &[(super::ANIMATION, 7)].into(),
            )?;
            assert_eq!(parts.len(), usize::from(written));
            if let Some(bytes) = record {
                assert_eq!(parts, [(super::ANIMATION, bytes.to_vec())]);
            }
        }
        Ok(())
    }

    /// The tracks of a session replace the record, and the save goes on when
    /// it cannot be read.
    #[test]
    fn a_live_track_reaches_the_record_and_a_bad_record_stays() -> anyhow::Result<()> {
        use crate::saved_world_objects::tests::recorded;
        use oh_formats::lot::{self, animation::AnimationState};
        use oh_world::native_objects::{NativeObjectState, NativeObjects, NativeSpatialComponents};
        let _guard = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let object = NativeObjectState {
            guid: 1,
            group: 1,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: NativeSpatialComponents::default(),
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
        let _mounted = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([object.clone()])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let empty: &[u8] = &[1, 0, 0];
        let saved = recorded(&[(super::ANIMATION, 7, empty)])?;
        let components = reader::component_queries::SavedComponents::from_saved(&saved);
        let clip = oh_dbpf::Tgi {
            type_id: oh_formats::types::CLIP,
            group: 9,
            instance: 5,
        };
        let mut package = oh_dbpf::PackageWriter::new();
        let bytes = reader::component_queries::playback::fixture_clip(5, 0.125);
        package.add(clip, &bytes, false)?;
        let _resources = crate::save_resource_scope::mount_saved_world(
            oh_dbpf::Package::from_bytes(package.finish()?)?.into(),
            None,
            None,
        )?;
        let mut readers = reader::READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let tracks = reader.components.entry(1).or_insert(components);
        tracks
            .animation_mut()
            .unwrap()
            .start(clip, 10_000, 1., false);
        for (record, tracks, lost) in [(empty, 1, 0), (&[1, 0], 0, 1)] {
            let table = lot::KeyTable {
                keys: Default::default(),
                tail: &[],
            };
            let mut keys = super::Keys::new(&[], table);
            let source = super::SourceRow {
                product: None,
                alternate: None,
                keys: keys.input.clone(),
                parts: vec![(super::ANIMATION, record.to_vec())],
                script: None,
                sequence: 0,
            };
            let mut writer = super::Writer::default();
            let versions = [(super::ANIMATION, 7)].into();
            let parts = super::encode(
                reader,
                &mut writer,
                &object,
                Some(source),
                &mut keys,
                &versions,
            )?;
            let [(super::ANIMATION, written)] = &parts[..] else {
                panic!("{parts:?}");
            };
            if tracks == 0 {
                assert_eq!(written, record);
            } else {
                let state = AnimationState::parse(written)?;
                assert_eq!(state.motions().len(), tracks);
            }
            assert_eq!(writer.lost_motion.values().sum::<usize>(), lost);
        }
        Ok(())
    }

    /// Four bits describe the running world and are not part of the record.
    #[test]
    fn a_written_location_leaves_out_the_running_state() -> anyhow::Result<()> {
        use oh_world::native_objects::{
            NativeLocation, NativeObjectState, NativeObjects, NativeSpatialComponents,
        };
        let _guard = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let readers = reader::READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        for (flags, stored) in [(0x19, 0), (0x409, 0), (0x34a7, 0x30a6), (0x86, 0x86)] {
            let object = NativeObjectState {
                guid: 1,
                group: 1,
                group_origin: [0.; 3],
                group_heading: 0.,
                destination_frame: None,
                spatial: NativeSpatialComponents::default(),
                lighting_dimmer: None,
                sacs: false,
                audio: false,
                catalog: None,
                preset: None,
                visual: None,
                slot_resource: None,
                managed_record: None,
                transform: None,
                location: Some(NativeLocation {
                    flags,
                    x: 18.5,
                    z: 10.5,
                    level: 1,
                }),
            };
            let data = super::location(reader, &object, 3, &[])?;
            assert_eq!(data[..4], u32::to_le_bytes(stored), "{flags:x}");
            assert_eq!(data[12..16], 1_i32.to_le_bytes());
        }
        Ok(())
    }

    #[test]
    fn a_new_steering_record_stores_the_flags_after_the_second_word() {
        let record = super::new_steering(1, 0x440, 6);
        assert_eq!(record.len(), 25);
        assert_eq!(record[..4], 1u32.to_le_bytes());
        assert_eq!(record[8..12], 0x440u32.to_le_bytes());
        assert!(record[12..].iter().all(|&byte| byte == 0));
        assert_eq!(super::new_steering(3, 0x440, 2), [3, 0, 0, 0, 0]);
        assert_eq!(super::new_steering(3, 0x440, 1), [3, 0, 0, 0]);
    }
}
