//! Resolve published CAS icons first. On a miss, the scripts dress a Sim of
//! their own with the part, and its model goes to the portrait renderer. Only
//! the design of a shared part is put on a detached installed outfit, which
//! never becomes a live actor, a script-visible outfit or a package resource.
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Weak,
};

use super::{lock, thumbnails, Arc, ImageObject, Mutex, OnceLock, PoisonError, Tgi, WINDOWS};
use crate::{
    household_thumbnails::Asked,
    resources, save_resource_scope as scope,
    thumbnail_frame::{blend_camera, cas_camera, PortraitV1},
    thumbnail_manager::{
        portraits,
        preparation::{self, Scene},
    },
};
use oh_formats::{
    casp,
    sim_presets::{self, BuilderOutfit, BuilderPart, Outfit, OutfitPart, OutfitXml},
    types,
};

mod tattoo;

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

fn sample_key(wanted: u32) -> Option<Tgi> {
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
            .filter(|set| set.category == sim_presets::EVERYDAY_OUTFIT)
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
    static SAMPLES: OnceLock<Mutex<BTreeMap<u32, Option<Tgi>>>> = OnceLock::new();
    let flags = age_gender & 0xff7f;
    let samples = SAMPLES.get_or_init(Default::default);
    let previous = samples
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&flags)
        .copied();
    let key = previous.unwrap_or_else(|| {
        let selected = sample_key(flags);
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

/// A part of the installation, without the preset in the group of its request.
fn installed(source: Tgi) -> Option<(Tgi, std::borrow::Cow<'static, [u8]>)> {
    let key = Tgi {
        group: source.group & 0xff00_0000,
        ..source
    };
    Some((key, resources::read_installed_resource(key).ok()?))
}

/// What the picture of a part shows. The flags of the request name the camera,
/// not those of the Sim that wears the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct View {
    body: u32,
    age_gender: u32,
    camera: i32,
}

impl View {
    fn new(
        key: Tgi,
        [category, applicability, clothing]: [u32; 3],
        [age_gender, body_type]: [u32; 2],
    ) -> Option<Self> {
        let body = if matches!(body_type, 0 | u32::MAX) {
            category
        } else {
            body_type
        };
        Some(Self {
            body,
            age_gender: if age_gender & 0xff7f != 0 {
                age_gender
            } else {
                applicability
            },
            camera: cas_camera(body, clothing, (key.group >> 27) + 1)?,
        })
    }

    fn of(key: Tgi, part: &casp::CasPart, wanted: [u32; 2]) -> Option<Self> {
        let flags = [part.category.0, part.applicability, part.clothing_flags];
        Self::new(key, flags, wanted)
    }
}

/// The flat picture of a tattoo, or else how its part is to be shown on a body.
enum Picture {
    Flat(Vec<u8>),
    Worn(View),
}

fn picture(
    source: Tgi,
    preset: i32,
    wanted: [u32; 2],
    design: Option<&[u8]>,
    extent: [u32; 2],
) -> Option<Picture> {
    let (key, bytes) = installed(source)?;
    let part = casp::parse(&bytes).ok()?;
    let view = View::of(key, &part, wanted)?;
    if TATTOOS.contains(&view.body) {
        let xml = match design {
            Some(xml) => xml,
            None => preset_xml(&part.presets, preset)?,
        };
        if let Some(png) = tattoo::picture(xml, extent) {
            return Some(Picture::Flat(png));
        }
    }
    Some(Picture::Worn(view))
}

/// Takes the picture of a part on the Sim that the scripts have dressed.
fn draw_scene(view: View, extent: [u32; 2], scene: &Scene) -> Option<Vec<u8>> {
    let model = scene.models.first()?;
    let request = PortraitV1 {
        outfit: model.character.outfit_key.into(),
        age_gender: view.age_gender,
        camera: view.camera,
        extent,
        ..Default::default()
    };
    portraits::render(request, &model.outfit_bytes, scene)
}

/// Whom the scripts dress for a part that several may wear: a man and an adult.
fn wearer(flags: u32) -> u32 {
    let one = |mask: u32, first: u32| match flags & first {
        0 => flags & mask,
        first => first,
    };
    flags & 0xcf00 | one(0x7f, 0x20) | one(0x3000, 0x1000)
}

/// The picture of a design that no preset holds yet, so that the scripts cannot
/// put it on. An installed everyday outfit wears it.
fn draw_design(source: Tgi, view: View, xml: Vec<u8>, extent: [u32; 2]) -> Option<Vec<u8>> {
    let (key, body) = (installed(source)?.0, view.body);
    let mut sample =
        build_cas_sample(wearer(view.age_gender)).or_else(|| build_cas_sample(view.age_gender))?;
    for existing in &mut sample.parts {
        if existing
            .category
            .or_else(|| existing.key.and_then(category))
            .is_some_and(|slot| conflicts(slot, body))
        {
            existing.key = None;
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
    draw(source, &sample, view.age_gender, view.camera, extent)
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

fn draw(
    source: Tgi,
    sample: &Outfit,
    age_gender: u32,
    camera: i32,
    extent: [u32; 2],
) -> Option<Vec<u8>> {
    let key = Tgi {
        type_id: types::SIMO,
        ..source
    };
    let request = PortraitV1 {
        outfit: key.into(),
        age_gender,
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
    let age_gender = sample.appearance.age_gender_species();
    draw(source, sample, age_gender, camera, extent)
}

/// The picture of a part for the startup pass, on the prepared Sim.
pub(crate) fn render_cas(
    source: Tgi,
    preset: i32,
    extent: [u32; 2],
    age_gender: u32,
    scene: &Scene,
) -> Option<Vec<u8>> {
    match picture(source, preset, [age_gender, 0], None, extent)? {
        Picture::Flat(png) => Some(png),
        Picture::Worn(view) => draw_scene(view, extent, scene),
    }
}

/// Render an exported material on the selected CAS part without modifying
/// its installed preset, the active Sim or the ordinary thumbnail cache.
pub(crate) fn render_cas_design(source: Tgi, xml: &[u16], extent: [u32; 2]) -> Option<Vec<u8>> {
    if source.type_id != types::CASP || xml.is_empty() || extent.contains(&0) {
        return None;
    }
    let xml: Vec<u8> = xml.iter().copied().flat_map(u16::to_le_bytes).collect();
    match picture(source, 0, [0, 0], Some(&xml), extent)? {
        Picture::Flat(png) => Some(png),
        Picture::Worn(view) => draw_design(source, view, xml, extent),
    }
}

type Targets = Vec<(u32, usize)>;

/// Pictures of parts that no package holds.
static WAITING: Mutex<VecDeque<Targets>> = Mutex::new(VecDeque::new());

/// Alive as long as the scripts prepare a part. A cancelled request drops it.
static PREPARING: Mutex<Weak<()>> = Mutex::new(Weak::new());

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

/// Starts one waiting picture. A drawn part holds up the pass and with it the
/// input of the player, so the next one waits for the end of the last. What is
/// released in the meantime is then never prepared.
pub(in crate::windows) fn draw_cas() {
    let mut preparing = PREPARING.lock().unwrap_or_else(PoisonError::into_inner);
    if preparing.strong_count() != 0 {
        return;
    }
    let Some((targets, step)) = draw_next(&WAITING, |targets| start(targets)) else {
        return;
    };
    let (job, view) = match step {
        Step::Done(state) => return thumbnails::finish(targets, state),
        Step::Prepare(job, view) => (job, view),
    };
    let ticket = Arc::new(());
    *preparing = Arc::downgrade(&ticket);
    drop(preparing);
    preparation::enqueue(vec![job.scene()], false, move |scenes| {
        let _ticket = ticket;
        let png = scenes
            .first()
            .and_then(|scene| draw_scene(view, job.extent, scene));
        let state = publish(job.owner, job.key, job.destination, png);
        thumbnails::finish(targets, state);
    });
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

enum Step {
    Done(thumbnails::State),
    Prepare(Job, View),
}

/// One picture of a part that the editor waits for.
struct Job {
    source: Tgi,
    preset: i32,
    wanted: [u32; 2],
    size: u32,
    extent: [u32; 2],
    key: Tgi,
    owner: u32,
    destination: Option<Destination>,
}

impl Job {
    fn scene(&self) -> preparation::Request {
        preparation::Request::part(self.source, self.preset, self.wanted[0], self.size)
    }
}

/// A shared ticket may have multiple surviving consumers. Rendering and
/// package publication must occur outside both the queue and registry locks.
fn start(targets: &[(u32, usize)]) -> Option<Step> {
    let (mut job, cache) = {
        let registry = lock(&WINDOWS);
        targets.iter().find_map(|(handle, i)| {
            let ImageObject::Thumbnail(image) = &registry.images.get(handle)?.source else {
                return None;
            };
            let item = image.variants.get(*i)?;
            let r = &image.request;
            let job = Job {
                source: r.source,
                preset: r.index,
                wanted: [r.age_gender, r.geometry],
                size: r.size,
                extent: item.extent,
                key: item.key,
                owner: image.owner,
                destination: None,
            };
            (r.source.type_id == types::CASP).then_some((job, item.cache))
        })?
    };
    job.destination = cache.then(|| destination(job.key)).flatten();
    let png = match picture(job.source, job.preset, job.wanted, None, job.extent) {
        Some(Picture::Worn(view)) => {
            // The scripts choose the wearer by the flags of the request.
            job.wanted[0] = view.age_gender;
            return Some(Step::Prepare(job, view));
        }
        Some(Picture::Flat(png)) => Some(png),
        None => None,
    };
    let state = publish(job.owner, job.key, job.destination, png);
    Some(Step::Done(state))
}

pub(super) type Destination = (Arc<oh_dbpf::Package>, Asked);

/// The image slot of the save as it is before the picture is taken.
pub(super) fn destination(key: Tgi) -> Option<Destination> {
    let package = scope::active_package().ok()??;
    let asked = scope::ask_thumbnail(&package, key)?;
    Some((package, asked))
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
    if let Some((package, asked)) = destination {
        scope::publish_asked_thumbnail(&package, key, asked, png);
    }
    thumbnails::State::Packed(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scripts_dress_the_sim_of_a_part_by_the_flags_of_its_request() {
        // The hair of the chest, preset 3, for men of three ages.
        let job = Job {
            source: Tgi {
                type_id: types::CASP,
                group: 0x4800_0000,
                instance: 0xCA5,
            },
            preset: 3,
            wanted: [0x1170, 39],
            size: 1,
            extent: [64; 2],
            key: EMPTY,
            owner: 0,
            destination: None,
        };
        let scene = job.scene();
        assert_eq!((scene.template, scene.target), (types::CASP.into(), 0xCA5));
        assert_eq!((scene.index, scene.size, scene.kind), (3, 1, 1));
        // The second value would show the Sim of the editor instead.
        assert_eq!(scene.values, [0x1170, 0, 0x4800_0000]);
    }

    #[test]
    fn a_part_is_seen_with_the_flags_of_its_request() {
        let view = |wanted| View::new(EMPTY, [5, 0x3070, 0], wanted).expect("a camera");
        let top = cas_camera(5, 0, 1).expect("a camera");
        let shown = |view: View| (view.body, view.age_gender, view.camera);
        assert_eq!(shown(view([0x2110, 5])), (5, 0x2110, top));
        assert_eq!(shown(view([0, 0])), (5, 0x3070, top));
        assert_eq!(view([0, 39]).body, 39);
    }

    #[test]
    fn a_design_for_everybody_is_worn_by_a_grown_man() {
        assert_eq!(wearer(0x317c), 0x1120);
        assert_eq!(wearer(0x2110), 0x2110);
        assert_eq!(wearer(0x3104), 0x1104);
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
