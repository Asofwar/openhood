//! Resolve published CAS icons first. On a miss, dress a detached installed
//! outfit and send an owned SIMO to the portrait renderer. The sample never
//! becomes a live actor, a script-visible outfit or a package resource.
use std::collections::{BTreeMap, VecDeque};

use super::{lock, thumbnails, Arc, ImageObject, Mutex, OnceLock, PoisonError, Tgi, WINDOWS};
use crate::{
    resources, save_resource_scope as scope,
    thumbnail_frame::{blend_camera, cas_camera, PortraitV1},
    thumbnail_manager::{portraits, preparation::Scene},
};
use oh_formats::{
    casp,
    sim_presets::{self, BuilderOutfit, BuilderPart, Outfit, OutfitPart, OutfitXml},
    types,
};

mod tattoo;

/// The category of the outfit of a Sim that wears nothing.
const BARE_OUTFIT: u32 = 1;

const EMPTY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};

pub(crate) fn cas_thumbnail(
    raw: [u8; 16],
    preset: i32,
    body_type: u32,
    age_gender: u32,
    size: i32,
    live: bool,
) -> u32 {
    thumbnails::thumbnail_image(
        raw, 0, preset, age_gender, size, live, 0, 0, body_type, 0, 0, live, 0,
    )
    .unwrap_or(0)
}

fn matches(flags: u32, wanted: u32) -> bool {
    let species = |value: u32| match value & 0xcf00 {
        0 => 0x100,
        species => species,
    };
    species(flags) == species(wanted)
        && [0x7f, 0x3000]
            .iter()
            .all(|&mask| wanted & mask == 0 || flags & wanted & mask != 0)
}

fn category(key: Tgi) -> Option<u32> {
    let record = resources::cas_part(key);
    (record[..4] != [0; 4])
        .then(|| u32::from_le_bytes(record[20..24].try_into().expect("body type")))
}

fn sample_key(wanted: u32, category_wanted: u32) -> Option<Tgi> {
    let vfs = resources::player_vfs().ok()?;
    let load = |key: Tgi| {
        let row = vfs.get(&key)?;
        let data = vfs.read(&row).ok()?;
        let outfit = sim_presets::parse_simo(&data).ok()?;
        let flags = outfit.appearance.age_gender_species();
        if !matches(flags, wanted) || outfit.parts.is_empty() {
            return None;
        }
        let mut parts = 0u64;
        for part in &outfit.parts {
            let Some(category) = part.category.or_else(|| part.key.and_then(category)) else {
                continue;
            };
            parts |= 1u64.checked_shl(category).unwrap_or(0);
        }
        let paired = parts & (1 << 5) != 0 && parts & (1 << 6) != 0;
        let full = parts & (1 << 4) != 0;
        let pet = parts & (1 << 47) != 0;
        (paired || full || pet).then_some(paired || pet)
    };
    // Prefer the everyday set with separate upper/lower garments. This also
    // keeps a counterpart visible when the selected part covers only one half.
    let mut fallback = None;
    for row in vfs.iter_type(types::SIME) {
        let Ok(data) = vfs.read(&row) else { continue };
        let Ok(categories) = sim_presets::parse_sime_outfits(&data) else {
            continue;
        };
        for key in categories
            .iter()
            .filter(|set| set.category == category_wanted)
            .flat_map(|set| set.outfits.iter().copied())
        {
            match load(key) {
                Some(true) => return Some(key),
                Some(false) => {
                    fallback.get_or_insert(key);
                }
                None => {}
            }
        }
    }
    // A loose outfit does not say what it is for.
    if category_wanted != sim_presets::EVERYDAY_OUTFIT {
        return fallback;
    }
    for row in vfs.iter_type(types::SIMO) {
        let key = row.tgi();
        match load(key) {
            Some(true) => return Some(key),
            Some(false) => {
                fallback.get_or_insert(key);
            }
            None => {}
        }
    }
    fallback
}

pub(crate) fn build_cas_sample(age_gender: u32) -> Option<Outfit> {
    sample_outfit(age_gender, sim_presets::EVERYDAY_OUTFIT)
}

fn sample_outfit(age_gender: u32, category: u32) -> Option<Outfit> {
    type Found = BTreeMap<(u32, u32), Option<Tgi>>;
    static SAMPLES: OnceLock<Mutex<Found>> = OnceLock::new();
    let flags = (age_gender & 0xff7f, category);
    let samples = SAMPLES.get_or_init(Default::default);
    let previous = samples
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&flags)
        .copied();
    let key = previous.unwrap_or_else(|| {
        let selected = sample_key(flags.0, category);
        samples
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(flags, selected);
        selected
    })?;
    let bytes = resources::read_installed_resource(key).ok()?;
    sim_presets::parse_simo(&bytes).ok()
}

fn conflicts(slot: u32, replace: u32) -> bool {
    slot == replace || matches!((slot, replace), (4, 5 | 6) | (5 | 6, 4))
}

/// The slots of the clothes that lie over the hair of the body.
fn over_hair(body: u32) -> &'static [u32] {
    match body {
        39..=44 => &[4, 5],
        45 | 46 => &[4, 6, 7],
        _ => &[],
    }
}

/// Takes off the clothes in `slots` and puts the bare parts of the body in
/// every slot that is left empty.
fn undress(sample: &mut Outfit, slots: &[u32], bare: Outfit) {
    let slot_of = |part: &OutfitPart| part.category.or_else(|| part.key.and_then(category));
    for part in &mut sample.parts {
        if slot_of(part).is_some_and(|slot| slots.contains(&slot)) {
            part.key = None;
        }
    }
    let worn = |slot| {
        let mut parts = sample.parts.iter().filter(|part| part.key.is_some());
        parts.any(|part| slot_of(part) == Some(slot))
    };
    let whole = worn(4);
    let added = bare.parts.into_iter().filter(|part| {
        slot_of(part).is_some_and(|slot| match slot {
            5 | 6 => !whole && !worn(slot),
            7 => !worn(slot),
            _ => false,
        })
    });
    let added = added.map(|part| OutfitPart {
        category: slot_of(&part),
        material_pairs: Vec::new(),
        ..part
    });
    let added = added.collect::<Vec<_>>();
    sample.parts.extend(added);
}

/// Body types of a part whose picture shows no body.
const TATTOOS: [u32; 2] = [33, 34];

/// The scripts name a preset by its number, and the numbers of a part can come
/// in any order. Without a number the first preset is shown.
fn preset_xml<'a>(presets: &[casp::Preset<'a>], number: i32) -> Option<&'a [u8]> {
    let mut presets = presets.iter();
    let found = if number > 0 {
        presets.find(|preset| u32::try_from(number) == Ok(preset.marker))
    } else {
        let first = presets.next();
        if first.is_none() {
            return Some(&[]);
        }
        first
    };
    found.map(|preset| preset.xml_utf16le)
}

/// The picture of a part, in the colors of `design` or else of its preset.
fn draw_part(
    source: Tgi,
    preset: i32,
    [age_gender, body_type]: [u32; 2],
    design: Option<Vec<u8>>,
    extent: [u32; 2],
) -> Option<Vec<u8>> {
    let key = Tgi {
        group: source.group & 0xff00_0000,
        ..source
    };
    let bytes = resources::read_installed_resource(key).ok()?;
    let part = casp::parse(&bytes).ok()?;
    let body = if matches!(body_type, 0 | u32::MAX) {
        part.category.0
    } else {
        body_type
    };
    let xml = match design {
        Some(xml) => xml,
        None => preset_xml(&part.presets, preset)?.to_vec(),
    };
    if TATTOOS.contains(&body) {
        if let Some(png) = tattoo::picture(&xml, extent) {
            return Some(png);
        }
    }
    let flags = if age_gender & 0xff7f != 0 {
        age_gender
    } else {
        part.applicability
    };
    let mut sample = build_cas_sample(flags)?;
    for existing in &mut sample.parts {
        if existing
            .category
            .or_else(|| existing.key.and_then(category))
            .is_some_and(|slot| conflicts(slot, body))
        {
            existing.key = None;
        }
    }
    let covering = over_hair(body);
    if !covering.is_empty() {
        if let Some(bare) = sample_outfit(flags, BARE_OUTFIT) {
            undress(&mut sample, covering, bare);
        }
    }
    let index = sample.parts.len();
    sample.parts.push(OutfitPart {
        key: Some(key),
        category: Some(body),
        material_pairs: Vec::new(),
    });
    sample.xml.push(OutfitXml {
        part_index: index,
        marker: 0,
        xml_utf16le: xml,
    });
    let product = (key.group >> 27) + 1;
    let camera = cas_camera(body, part.clothing_flags, product)?;
    draw(source, &sample, camera, extent)
}

fn encode(sample: &Outfit) -> Option<Vec<u8>> {
    let mut parts = Vec::new();
    for (index, slot) in sample.parts.iter().enumerate() {
        let Some(key) = slot.key else { continue };
        let preset = match sample.xml_preset(index) {
            Some(xml) => xml
                .xml_utf16le
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect(),
            None => sample.compiled_preset_xml(index).ok()?.unwrap_or_default(),
        };
        let mut materials = [[EMPTY; 2]; 5];
        for (out, pair) in materials.iter_mut().zip(&slot.material_pairs) {
            *out = pair.map(|item| item.unwrap_or(EMPTY));
        }
        parts.push(BuilderPart {
            key,
            category: slot.category.or_else(|| category(key))?,
            materials,
            preset,
        });
    }
    let face_blends = sample
        .face_blends
        .iter()
        .filter_map(|blend| Some((blend.key?, blend.weight)))
        .collect::<Vec<_>>();
    let look = &sample.appearance;
    let [heavy, fit, thin] = look.body_weights.unwrap_or_default();
    BuilderOutfit {
        uniform_components: sample.uniform_components,
        age_gender_species: look.age_gender_species(),
        skin_tone: look.skin_tone.unwrap_or(EMPTY),
        skin_tone_index: look.skin_tone_position.unwrap_or_default(),
        morph_weights: [heavy, fit, thin, look.morph_d.unwrap_or_default()],
        secondary_normal_map_weights: [
            look.muscle.unwrap_or_default(),
            look.breast.unwrap_or_default(),
        ],
        hair_colors: look
            .hair_colors
            .or_else(|| crate::sim_builder::legacy_outfit_colors().ok())?,
        num_curls: look.num_curls.unwrap_or_default(),
        curl_pixel_radius: look.curl_pixel_radius.unwrap_or_default(),
        fur_map: look.fur_map.unwrap_or(EMPTY),
        parts: &parts,
        face_blends: &face_blends,
    }
    .encode()
    .ok()
}

fn draw(source: Tgi, sample: &Outfit, camera: i32, extent: [u32; 2]) -> Option<Vec<u8>> {
    let key = Tgi {
        type_id: types::SIMO,
        ..source
    };
    let request = PortraitV1 {
        outfit: key.into(),
        age_gender: sample.appearance.age_gender_species(),
        camera,
        extent,
        ..Default::default()
    };
    portraits::render(request, &encode(sample)?, &Scene::default())
}

/// Renders the whole outfit, or its face for a preset of the given region.
pub(crate) fn render_sample(
    source: Tgi,
    sample: &Outfit,
    region: Option<u32>,
    extent: [u32; 2],
) -> Option<Vec<u8>> {
    let camera = region.map_or_else(|| cas_camera(0, 0, 0), |region| Some(blend_camera(region)))?;
    draw(source, sample, camera, extent)
}

pub(crate) fn render_cas(
    source: Tgi,
    preset: i32,
    extent: [u32; 2],
    age_gender: u32,
) -> Option<Vec<u8>> {
    draw_part(source, preset, [age_gender, 0], None, extent)
}

/// Render an exported material on the selected CAS part without modifying
/// its installed preset, the active Sim or the ordinary thumbnail cache.
pub(crate) fn render_cas_design(source: Tgi, xml: &[u16], extent: [u32; 2]) -> Option<Vec<u8>> {
    if source.type_id != types::CASP || xml.is_empty() || extent.contains(&0) {
        return None;
    }
    let xml = xml.iter().copied().flat_map(u16::to_le_bytes).collect();
    draw_part(source, 0, [0, 0], Some(xml), extent)
}

type Targets = Vec<(u32, usize)>;

/// Pictures of parts that no package holds.
static WAITING: Mutex<VecDeque<Targets>> = Mutex::new(VecDeque::new());

/// Takes a picture of a part for `draw_cas`, or refuses one of anything else.
pub(in crate::windows) fn request_cas(targets: &[(u32, usize)]) -> bool {
    let part = {
        let registry = lock(&WINDOWS);
        targets.iter().any(|(handle, _)| {
            matches!(
                registry.images.get(handle).map(|image| &image.source),
                Some(ImageObject::Thumbnail(image)) if image.request.source.type_id == types::CASP
            )
        })
    };
    if part {
        WAITING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(targets.to_vec());
    }
    part
}

/// Draws one waiting picture. A drawn part can take most of a second, and the
/// input of the player waits for the end of the pass.
pub(in crate::windows) fn draw_cas() {
    if let Some((targets, state)) = draw_next(&WAITING, |targets| complete_cas(targets)) {
        thumbnails::finish(targets, state);
    }
}

/// Goes past the pictures that `draw` declines, their images are released.
fn draw_next<T, R>(
    waiting: &Mutex<VecDeque<T>>,
    mut draw: impl FnMut(&T) -> Option<R>,
) -> Option<(T, R)> {
    loop {
        let next = waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()?;
        if let Some(drawn) = draw(&next) {
            return Some((next, drawn));
        }
    }
}

/// A shared ticket may have multiple surviving consumers. Rendering and
/// package publication must occur outside both the queue and registry locks.
fn complete_cas(targets: &[(u32, usize)]) -> Option<thumbnails::State> {
    let (source, preset, age, body, extent, key, cache, owner) = {
        let registry = lock(&WINDOWS);
        targets.iter().find_map(|(handle, i)| {
            let ImageObject::Thumbnail(image) = &registry.images.get(handle)?.source else {
                return None;
            };
            let item = image.variants.get(*i)?;
            let r = &image.request;
            (r.source.type_id == types::CASP).then_some((
                r.source,
                r.index,
                r.age_gender,
                r.geometry,
                item.extent,
                item.key,
                item.cache,
                image.owner,
            ))
        })?
    };
    let destination = cache.then(|| destination(key)).flatten();
    let png = draw_part(source, preset, [age, body], None, extent);
    Some(publish(owner, key, destination, png))
}

pub(super) type Destination = (Arc<oh_dbpf::Package>, u64);

/// The image slot of the save as it is before the picture is taken.
pub(super) fn destination(key: Tgi) -> Option<Destination> {
    let package = scope::active_package().ok()??;
    let version = scope::thumbnail_revision(&package, key)?;
    Some((package, version))
}

/// Stores a finished picture unless its world is gone.
pub(super) fn publish(
    owner: u32,
    key: Tgi,
    destination: Option<Destination>,
    png: Option<Vec<u8>>,
) -> thumbnails::State {
    let Some(png) = png else {
        return thumbnails::State::Failed;
    };
    if !crate::saved_native_reader::component_queries::thumbnail_template(0)
        .is_some_and(|(world, _)| world == owner)
    {
        return thumbnails::State::Failed;
    }
    let bytes = Arc::from(png.as_slice());
    if let Some((package, version)) = destination {
        scope::publish_thumbnail(&package, key, version, png);
    }
    thumbnails::State::Packed(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clothes_over_the_hair_of_the_body_give_way_to_bare_parts() {
        let outfit = |parts: &[(u32, u64)]| {
            let part = |&(slot, instance)| OutfitPart {
                key: Some(Tgi { instance, ..EMPTY }),
                category: Some(slot),
                material_pairs: Vec::new(),
            };
            Outfit {
                parts: parts.iter().map(part).collect(),
                ..crate::outfit_cache::tests::parsed(0x2010, &[])
            }
        };
        let worn = |clothes: &[(u32, u64)], hair| {
            let mut sample = outfit(clothes);
            let bare = outfit(&[(1, 90), (5, 95), (6, 96), (7, 97)]);
            undress(&mut sample, over_hair(hair), bare);
            let keys = sample.parts.iter().filter_map(|part| part.key);
            keys.map(|key| key.instance).collect::<Vec<_>>()
        };
        let pair = [(1, 10), (5, 15), (6, 16), (7, 17)];
        assert_eq!(worn(&pair, 39), [10, 16, 17, 95]);
        assert_eq!(worn(&pair, 46), [10, 15, 96, 97]);
        assert_eq!(worn(&[(1, 10), (4, 14)], 43), [10, 95, 96, 97]);
        assert!(over_hair(34).is_empty() && over_hair(5).is_empty());
    }

    #[test]
    fn a_preset_is_found_by_its_number() {
        let presets = [(3, b"c3"), (1, b"c1"), (2, b"c2")].map(|(marker, xml)| casp::Preset {
            xml_utf16le: xml,
            marker,
        });
        let at = |number| preset_xml(&presets, number);
        assert_eq!([at(1), at(3)], [Some(&b"c1"[..]), Some(b"c3")]);
        assert_eq!([at(0), at(-1)], [Some(&b"c3"[..]); 2]);
        assert_eq!(at(4), None);
        assert_eq!(preset_xml(&[], 0), Some(&b""[..]));
    }

    #[test]
    fn one_pass_draws_one_picture_and_drops_the_released_ones() {
        let waiting = Mutex::new(VecDeque::from([1, 2, 3, 4]));
        let mut seen = Vec::new();
        let mut pass = || {
            draw_next(&waiting, |&picture| {
                seen.push(picture);
                (picture % 2 == 0).then_some(())
            })
        };
        assert_eq!(pass(), Some((2, ())));
        assert_eq!(pass(), Some((4, ())));
        assert_eq!(pass(), None);
        assert_eq!(seen, [1, 2, 3, 4]);
    }

    #[test]
    fn one_piece_and_separates_exclude_each_other_only() {
        assert!(conflicts(5, 4) && conflicts(4, 6));
        assert!(conflicts(5, 5));
        assert!(!conflicts(5, 6));
        assert!(!conflicts(7, 4));
    }

    #[test]
    fn sample_selection_separates_gender_age_and_species() {
        assert!(matches(0x1120, 0x1020));
        assert!(!matches(0x1120, 0x2020));
        assert!(!matches(0x1120, 0x1010));
        assert!(!matches(0x1120, 0x1320));
    }
}
