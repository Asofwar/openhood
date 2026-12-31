//! Commands on the scene components of saved and script-created objects.

use super::READERS;
use super::{Reader, VisualBinding};
use crate::{model_frame::media::*, object_factory, recording::Frame};
use oh_dbpf::Tgi;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

pub(super) mod video;
pub(super) use video::{collect_finished, deliver_finished};
pub(crate) use video::{play, play_named, stop};

const EMPTY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};

fn revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone)]
enum Content {
    None,
    Frame(Arc<Frame>),
    Model(Arc<[u8]>),
}

#[derive(Clone)]
pub(crate) struct Row {
    owner: u64,
    kind: u32,
    key: Tgi,
    revision: u64,
    value: u32,
    parameters: [f32; 4],
    content: Content,
}

impl Row {
    fn new(owner: u64, kind: u32, key: Tgi, value: u32) -> Self {
        Self {
            owner,
            kind,
            key,
            value,
            parameters: [0.; 4],
            revision: revision(),
            content: Content::None,
        }
    }

    pub(crate) fn borrow(&self) -> SceneMediaV1 {
        let (bytes, width, height): (&[u8], _, _) = match &self.content {
            Content::Frame(frame) => (&frame.rgba, frame.width, frame.height),
            Content::Model(model) => (model, 0, 0),
            Content::None => (&[], 0, 0),
        };
        SceneMediaV1 {
            owner: self.owner,
            revision: self.revision,
            kind: self.kind,
            value: self.value,
            parameters: self.parameters,
            instance: self.key.instance,
            type_id: self.key.type_id,
            group: self.key.group,
            width,
            height,
            bytes: bytes.as_ptr(),
            len: bytes.len(),
        }
    }
}

#[derive(Default)]
struct Target {
    preload: BTreeMap<Tgi, Row>,
    glass: Option<Row>,
    skin: Option<Row>,
    normal: Option<Row>,
    painting: Option<Row>,
    video: Option<video::Player>,
}

#[derive(Default)]
pub(super) struct Media {
    /// Videos that a worker still opens, by their object.
    opening: BTreeMap<u64, video::Opening>,
    owners: BTreeMap<u64, Target>,
    pinned: BTreeMap<Tgi, Arc<Frame>>,
    models: BTreeMap<Tgi, Row>,
    rebuild: BTreeMap<u64, u64>,
}

impl Media {
    pub(super) fn forget(&mut self, guid: u64) {
        self.opening.remove(&guid);
        self.owners.remove(&guid);
    }

    fn texture(&self, key: Tgi) -> Option<Arc<Frame>> {
        self.pinned
            .get(&key)
            .cloned()
            .or_else(|| {
                self.owners.values().find_map(|target| {
                    if let Some(Row {
                        key: selected,
                        content: Content::Frame(image),
                        ..
                    }) = &target.painting
                    {
                        if key == *selected {
                            return Some(Arc::clone(image));
                        }
                    }
                    None
                })
            })
            .or_else(|| decode(key).map(Arc::new))
    }
}

fn decode(key: Tgi) -> Option<Frame> {
    let bytes = object_factory::saved_or_catalog(key).ok()??;
    let (width, height, rgba) = if let Ok(texture) = oh_formats::texture::parse(&bytes) {
        let (width, height) = texture.mips().first()?.dimensions();
        (width, height, texture.to_rgba8(0).ok()?)
    } else {
        let rgba = image::load_from_memory(&bytes).ok()?.to_rgba8();
        (rgba.width(), rgba.height(), rgba.into_raw())
    };
    Some(Frame {
        width,
        height,
        rgba,
    })
}

fn with_target(guid: u64, apply: impl FnOnce(&mut Reader)) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader.world.has_model_node(guid) || reader.world.saved_model_source(guid).is_some() {
        apply(reader);
    }
}

fn refresh(reader: &mut Reader, guid: u64) -> Option<()> {
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    let key = match reader.visual_bindings.get(&guid) {
        Some(VisualBinding::RefreshPrimary) => crate::time_controller::catalog_proxy(
            object.catalog?,
            &mut object_factory::saved_or_catalog,
        )
        .ok()?,
        Some(VisualBinding::Unresolved) => return None,
        _ => reader.world.saved_model_source(guid).or(object.visual)?,
    };
    let bindings =
        object_factory::read_model_bindings(key, object_factory::saved_or_catalog).ok()?;
    reader.world.bind_catalog_materials(guid, bindings);
    Some(())
}

/// Preloading cannot change the selected MTST or start its blend clock.
pub(crate) fn preload(guid: u64, name: Option<u32>) {
    let Some(name) = name.filter(|&hash| hash != 0) else {
        return;
    };
    with_target(guid, |reader| {
        if reader.world.catalog_bindings(guid).is_none() && refresh(reader, guid).is_none() {
            return;
        }
        let target = reader.scene_media.owners.entry(guid).or_default();
        reader.world.can_bind_material(guid, name, |key| {
            target
                .preload
                .entry(key)
                .or_insert_with(|| Row::new(guid, PRELOAD, key, name));
            true
        });
    });
}

/// Lets the open scene read the lot again.
pub(super) fn show_anew(reader: &mut Reader, lot: u64) {
    reader.build_changes.read_again(lot);
    reader.scene_media.rebuild.insert(lot, revision());
}

/// Compositors can be rebuilt before the viewer is open. Keep one generation
/// per lot, and let each consuming view invalidate its own old texture leases.
pub(crate) fn rebuild(lot: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if !reader.lot_ids.contains(&lot) {
        return;
    }
    let owners: Vec<_> = reader
        .world
        .iter()
        .filter(|o| super::scene_entry::location(reader, o.guid).is_some_and(|s| s.lot == lot))
        .map(|o| o.guid)
        .collect();
    for owner in owners {
        if reader.world.catalog_bindings(owner).is_some() {
            refresh(reader, owner);
        }
    }
    show_anew(reader, lot);
}

/// Lets the open scene read the lot again, as [`rebuild`] does, with the
/// materials of its objects as they are.
pub(crate) fn redraw(lot: u64) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            show_anew(reader, lot);
        }
    }
}

pub(crate) fn compositor_revision(lot: u64) -> u64 {
    READERS
        .lock()
        .ok()
        .and_then(|r| r.active.as_ref()?.scene_media.rebuild.get(&lot).copied())
        .unwrap_or(0)
}

pub(crate) fn forget_mesh(key: Tgi) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.scene_media.models.remove(&key);
        }
    }
}

fn material(name: &str, group: u32) -> Tgi {
    Tgi {
        type_id: oh_formats::types::DDS,
        instance: crate::clip_ids::name_hash(name.as_bytes()),
        group,
    }
}

/// The low seven bits select the surface. The next bit suppresses the
/// bump map of polished stone. Higher bits select a zero-based variant.
fn sculpture_maps(kind: u32) -> Option<(Tgi, Option<Tgi>)> {
    let selector = kind & 0x7f;
    let variant = kind >> 8;
    let (stem, group, variant) = match selector {
        1 => ("Clay", 0x1800_0000, variant),
        2 => ("Wood", 0x1800_0000, variant),
        3 => ("Bronze", 0, 0),
        4 => ("Stone", 0, variant),
        16 => {
            return Some((
                material("ImpostorDetailTexture", 0),
                Some(material("mediaIce01_n", 0x1800_0000)),
            ))
        }
        64 => ("Gold", 0x7000_0000, 0),
        _ => return None,
    };
    let digit = char::from_digit(variant.checked_add(1)?, 10)?;
    let key = |usage: &str| material(&format!("media{stem}0{digit}_{usage}"), group);
    let normal = (selector != 4 || kind & 0x80 == 0).then(|| key("n"));
    Some((key("d"), normal))
}

pub(crate) fn burn(guid: u64) {
    with_target(guid, |reader| {
        if reader.world.has_visual_state(guid) {
            reader
                .scene_media
                .owners
                .entry(guid)
                .or_default()
                .glass
                .get_or_insert_with(|| Row::new(guid, GLASS, EMPTY, 0));
        }
    });
}

fn sculpture_parameters(ice: bool) -> Option<[f32; 4]> {
    use oh_formats::shader_constants::Library;
    use std::{fs::File, io::BufReader, path::PathBuf, sync::OnceLock};
    static PARAMS: OnceLock<[[f32; 4]; 2]> = OnceLock::new();
    let index = usize::from(ice);
    if let Some(fields) = PARAMS.get() {
        return Some(fields[index]);
    }
    let root = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR")?);
    let file = File::open(root.join("Game/Bin/Shaders_Win32.precomp")).ok()?;
    let mut library = Library::open(BufReader::with_capacity(64 * 1024, file))?;
    let opaque = library.find("SculptureOpaque", None, None)?;
    let glass = library.find("SculptureIce", None, None)?;
    let lookup =
        |rows: &[(u32, [f32; 4])], n| rows.iter().find_map(|&(slot, v)| (slot == n).then_some(v));
    let opaque = lookup(&library.pixel(opaque)?, 15)?;
    let glass = library.pixel(glass)?;
    let [r, g, b, _] = lookup(&glass, 15)?;
    let amount = lookup(&glass, 12)?[0];
    Some(PARAMS.get_or_init(|| [opaque, [r, g, b, amount]])[index])
}

pub(crate) fn sculpture(guid: u64, kind: u32) {
    let maps = sculpture_maps(kind);
    // Reading the installed data must not hold the mounted world lock.
    let parameters = maps.and_then(|_| sculpture_parameters(kind & 0x7f == 16));
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader
        .world
        .set_sculpture_enabled(guid, kind != 0)
        .is_some()
    {
        let target = reader.scene_media.owners.entry(guid).or_default();
        target.skin = maps.map(|(key, _)| {
            let mut row = Row::new(guid, SCULPTURE, key, kind);
            if let Some(values) = parameters {
                row.parameters = values;
            }
            row
        });
        target.normal = maps
            .and_then(|(_, key)| key)
            .map(|key| Row::new(guid, SCULPTURE_NORMAL, key, kind));
    }
}

pub(crate) fn paint(guid: u64, key: Tgi, level: u32) {
    with_target(guid, |reader| {
        // The invalid key explicitly clears a slide deck. Keep resident
        // textures alive when another object changes its reveal stage.
        let media = &mut reader.scene_media;
        let painting = (key != EMPTY).then(|| {
            let mut row = Row::new(guid, PAINTING, key, level);
            if let Some(frame) = media.texture(key) {
                row.content = Content::Frame(frame);
            }
            row
        });
        media.owners.entry(guid).or_default().painting = painting;
    });
}

pub(crate) fn retain_painting(key: Tgi, in_use: bool, by_sim: bool) {
    if key == EMPTY || (!in_use && !by_sim) {
        return;
    }
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let media = &mut reader.scene_media;
    if !in_use {
        media.pinned.remove(&key);
    } else if let Some(frame) = media.texture(key) {
        media.pinned.insert(key, frame);
    }
}

pub(crate) fn snapshot(owners: &[u64]) -> Option<Vec<Row>> {
    let mut readers = READERS.lock().ok()?;
    let Some(reader) = readers.active.as_mut() else {
        return Some(Vec::new());
    };
    let mut result = Vec::new();
    let mut active_models = BTreeSet::new();
    let media = &mut reader.scene_media;
    for &guid in owners {
        if let Some(key) = reader
            .world
            .saved_model_source(guid)
            .filter(crate::sculpture::is_sculpture)
        {
            active_models.insert(key);
            if let std::collections::btree_map::Entry::Vacant(entry) = media.models.entry(key) {
                if let Ok(Some(bytes)) =
                    crate::save_resource_scope::with_resource(&key, |b| Ok(Arc::<[u8]>::from(b)))
                {
                    let mut row = Row::new(guid, MODEL, key, 0);
                    row.content = Content::Model(bytes);
                    entry.insert(row);
                }
            }
            if let Some(row) = media.models.get(&key) {
                result.push(Row {
                    owner: guid,
                    ..row.clone()
                });
            }
        }
        let Some(target) = media.owners.get_mut(&guid) else {
            continue;
        };
        result.extend(target.preload.values().cloned());
        result.extend(target.glass.iter().cloned());
        result.extend(target.skin.iter().cloned());
        result.extend(target.normal.iter().cloned());
        result.extend(target.painting.iter().cloned());
        if let Some(player) = &target.video {
            result.extend(player.frame());
        }
    }
    media.models.retain(|key, _| active_models.contains(key));
    Some(result)
}

/// Snapshot the direct attachment list before modifying it. The normal
/// destruction path lets a one-shot emitter finish in world space. An
/// explicit kill additionally drops its draw and sound state immediately.
pub(crate) fn detach(owner: u64, destroy: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut() {
        detach_in(reader, owner, destroy);
    }
}

/// Lets go of the effects that end by themselves and hang on `owner`.
pub(super) fn detach_in(reader: &mut Reader, owner: u64, destroy: bool) {
    let effects: Vec<_> = reader
        .world
        .children(owner)
        .filter(|child| {
            reader
                .world
                .effect(child.guid)
                .is_some_and(|effect| effect.auto_destroy)
        })
        .map(|child| child.guid)
        .collect();
    for effect in effects {
        if !destroy {
            super::slot_links::trace_unplaced(reader, effect, "detach_effects");
            super::slot_links::detach(reader, effect);
        } else if super::destroy_dynamic_in(reader, effect).is_some() {
            reader.particle_scene.remove(effect, &mut reader.sounds);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_sculpture_variants_keep_their_product_and_normal() {
        let (color, normal) = sculpture_maps(2 | (2 << 8)).unwrap();
        assert_eq!(color, material("mediaWood03_d", 0x1800_0000));
        assert_eq!(normal, Some(material("mediaWood03_n", 0x1800_0000)));
        let stone = sculpture_maps(4 | (1 << 8)).unwrap();
        let smooth = sculpture_maps(4 | 0x80 | (1 << 8)).unwrap();
        assert_eq!(stone.0, smooth.0);
        assert!(stone.1.is_some() && smooth.1.is_none());
        assert_eq!(sculpture_maps(3), sculpture_maps(3 | (2 << 8)));
        assert!(sculpture_maps(0).is_none());
    }
}
