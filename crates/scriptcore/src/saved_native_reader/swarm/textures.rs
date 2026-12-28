//! Swarm parameters are per effect, including values assigned before Start.
//! The library and its authored images are shared by independent instances.
use std::{collections::BTreeMap, sync::Arc};

use crate::{
    particle_frame::ParticleImageV1,
    ui_image_frame::{UiImageKeyV1, UiImageV1},
};

use super::{mark_unrestored, READERS};

pub(crate) struct Image {
    pub(crate) layer: UiImageV1,
    pub(crate) bytes: Option<Arc<[u8]>>,
    /// The picture of a product that is drawn after this image was made.
    pub(crate) late: Option<crate::windows::Late>,
}

impl Image {
    fn texture(instance: u64, group: u32) -> Self {
        Self {
            layer: UiImageV1 {
                key: UiImageKeyV1 {
                    type_id: oh_formats::types::DDS,
                    group,
                    instance,
                },
                ..Default::default()
            },
            bytes: None,
            late: None,
        }
    }

    pub(super) fn packet(&self) -> ParticleImageV1 {
        let late = self.late.as_ref().and_then(|late| late.get());
        let mut image = self.layer;
        if let Some(late) = late {
            image.thumbnail_state = if late.is_some() { 2 } else { 4 };
        }
        let (bytes, len) = self
            .bytes
            .as_deref()
            .or_else(|| late?.as_deref())
            .map_or((std::ptr::null(), 0), |b| (b.as_ptr(), b.len()));
        ParticleImageV1 { image, bytes, len }
    }
}

#[derive(Default)]
pub(super) struct Overrides {
    // The first write fixes the width in words, including an incomplete tail.
    width: Option<usize>,
    textures: BTreeMap<u8, Arc<Image>>,
    thumbnails: BTreeMap<u8, Arc<Image>>,
    // The beam reads a signed instance and an optional selector from the
    // first two words of the same parameter. It does not read thumbnail slots.
    beam: Option<(Option<u8>, Arc<Image>)>,
    live_beams: BTreeMap<Option<u8>, Arc<Image>>,
    // A live emitter keeps its current binding when a write addresses only
    // other sets. New emitters instead read the latest parameter block.
    active: Option<BTreeMap<u8, Arc<Image>>>,
}

type Reference = (u64, i32, u32);

impl Overrides {
    pub(super) fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn set_words(&mut self, words: &[i32]) {
        if words.is_empty()
            || words.len() > usize::from(u16::MAX)
            || *self.width.get_or_insert(words.len()) != words.len()
        {
            return;
        }
        self.bind_beam(words[0], words.get(1).copied());
        let refs: Vec<_> = words
            .chunks_exact(4)
            .map(|record| {
                let key = u64::from(record[0] as u32) | (u64::from(record[1] as u32) << 32);
                (key, record[2], record[3] as u32)
            })
            .collect();
        self.bind(&refs);
    }

    pub(super) fn start(&mut self) {
        self.live_beams.clear();
        if let Some((set, image)) = &self.beam {
            self.live_beams.insert(*set, Arc::clone(image));
        }
        let mut active = self.textures.clone();
        active.extend(
            self.thumbnails
                .iter()
                .map(|(&set, image)| (set, Arc::clone(image))),
        );
        self.active = Some(active);
    }

    fn update(&mut self, values: &[Reference]) {
        let width = 4 * values.len();
        if *self.width.get_or_insert(width) != width {
            return;
        }
        if let Some(&(instance, _, _)) = values.first() {
            self.bind_beam(instance as i32, Some((instance >> 32) as i32));
        }
        self.bind(values);
    }

    fn bind_beam(&mut self, instance: i32, set: Option<i32>) {
        let Ok(set) = set.map(u8::try_from).transpose() else {
            self.beam = None;
            return;
        };
        let image = Arc::new(Image::texture(i64::from(instance) as u64, 0));
        if self.is_active() {
            self.live_beams.insert(set, Arc::clone(&image));
        }
        self.beam = Some((set, image));
    }

    pub(super) fn lookup_beam(&self, set: u8) -> Option<Arc<Image>> {
        let image = if self.is_active() {
            self.live_beams
                .get(&Some(set))
                .or_else(|| self.live_beams.get(&None))?
        } else {
            let (selector, image) = self.beam.as_ref()?;
            if selector.is_some_and(|s| s != set) {
                return None;
            }
            image
        };
        (image.layer.key.instance != u64::MAX).then(|| Arc::clone(image))
    }

    fn bind(&mut self, values: &[Reference]) {
        let mut next = BTreeMap::new();
        for &(instance, set, group) in values {
            let Ok(set) = u8::try_from(set) else { continue };
            let image = Arc::new(Image::texture(instance, group));
            if let Some(active) = &mut self.active {
                // Thumbnail bindings carry the same sentinel as the original
                // texture. The live handler compares both halves of the hash.
                let old = active
                    .get(&set)
                    .filter(|i| i.layer.thumbnail_state == 0)
                    .map_or(u64::MAX, |i| i.layer.key.instance);
                if old != instance {
                    active.insert(set, Arc::clone(&image));
                }
            }
            next.insert(set, image);
        }
        self.textures = next;
    }

    fn set_thumbnail(&mut self, set: i32, image: Arc<Image>) {
        if matches!(set, 2 | 4) {
            if let Some(active) = &mut self.active {
                active.insert(set as u8, Arc::clone(&image));
            }
            self.thumbnails.insert(set as u8, image);
        }
    }

    pub(super) fn lookup(&self, set: u8) -> Option<Arc<Image>> {
        match &self.active {
            Some(active) => active.get(&set),
            None => self
                .thumbnails
                .get(&set)
                .or_else(|| self.textures.get(&set)),
        }
        .filter(|image| image.layer.thumbnail_state != 0 || image.layer.key.instance != u64::MAX)
        .cloned()
    }
}

fn change(guid: u64, entry: &'static str, apply: impl FnOnce(u32, &mut Overrides) -> bool) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if reader.world.effect(guid).is_none() {
        mark_unrestored(reader, guid, entry);
        return 0;
    }
    let scene = &mut reader.particle_scene;
    let state = scene.textures.entry(guid).or_default();
    if state.active.is_none() && scene.instances.contains_key(&guid) {
        state.start();
    }
    i8::from(apply(reader.handle, state))
}

pub(crate) fn set(guid: u64, values: &[Reference]) -> i8 {
    let entry = match values.len() {
        1 => "Swarm_SetEffectTextureOverride",
        2 => "Swarm_SetEffectDoubleTextureOverride",
        _ => return 0,
    };
    change(guid, entry, |_, state| {
        state.update(values);
        true
    })
}

pub(crate) fn headline(guid: u64, text: Option<Vec<u16>>) -> i8 {
    const ENTRY: &str = "Swarm_SetEffectHeadlineTextureOverride";
    let Some(text) = text else { return 0 };
    let owner = {
        let Ok(mut readers) = READERS.lock() else {
            return 0;
        };
        let Some(reader) = readers.active.as_mut() else {
            return 0;
        };
        if reader.world.effect(guid).is_none() {
            mark_unrestored(reader, guid, ENTRY);
            return 0;
        }
        reader.handle
    };
    // Font loading must not hold the active reader while it enters the VFS.
    let Some(bytes) = crate::windows::effect_headline(&String::from_utf16_lossy(&text)) else {
        eprintln!("Swarm headline for {guid:#018X}: could not render the installed font");
        // The native result reports delivery even when the font manager
        // cannot make a new image. Leave the prior binding in place.
        return change(guid, ENTRY, |current, _| current == owner);
    };
    change(guid, ENTRY, |current, state| {
        if current != owner {
            return false;
        }
        // The key is private to the particle snapshot, never resolved through a package.
        let instance = text.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &c| {
            h.wrapping_mul(0x100_0000_01b3) ^ u64::from(c)
        });
        let mut image = Image::texture(instance, u32::MAX);
        image.layer.thumbnail_state = 2;
        image.layer.world = owner;
        image.bytes = Some(bytes.into());
        state.set_thumbnail(4, Arc::new(image));
        true
    })
}

pub(crate) fn thumbnail(
    guid: u64,
    key: [u8; 16],
    template: u64,
    index: i32,
    size: i32,
    material_state: (u32, u32),
    set: i32,
) -> i8 {
    const ENTRY: &str = "Swarm_SetEffectThumbnailTextureOverride";
    // The resolver can re-enter the reader to select the saved subject and
    // load its outfit. Finish it before locking the particle scene.
    let (geometry, material) = material_state;
    let Some(result) =
        crate::windows::effect_thumbnail(key, template, index, size, geometry, material)
    else {
        crate::saved_native_reader::record_initialization_stub(ENTRY);
        return 0;
    };
    let Some(image) = result else { return 0 };
    change(guid, ENTRY, |owner, state| {
        if image.layer.world != owner {
            return false;
        }
        state.set_thumbnail(set, Arc::new(image));
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(state: &Overrides, set: u8) -> Option<(u64, u32)> {
        let image = state.lookup(set)?;
        Some((image.layer.key.instance, image.layer.key.group))
    }

    #[test]
    fn signed_texture_words_reassemble_two_complete_resource_keys() {
        let mut state = Overrides::default();
        state.set_words(&[-2, -3, 2, -4, 9, 2, 4, 3]);
        assert_eq!(key(&state, 2), Some((0xffff_fffd_ffff_fffe, 0xffff_fffc)));
        assert_eq!(key(&state, 4), Some((0x2_0000_0009, 3)));
    }

    #[test]
    fn generic_and_typed_texture_calls_share_one_word_width() {
        let mut state = Overrides::default();
        state.set_words(&[19, 0, 4, 8, 7]);
        state.update(&[(23, 4, 9)]);
        assert_eq!(key(&state, 4), Some((19, 8)));
        state.set_words(&[21, 0, 4, 5, 1]);
        assert_eq!(key(&state, 4), Some((21, 5)));
    }

    #[test]
    fn slot_numbers_are_signed_words_and_updates_keep_their_first_width() {
        let mut state = Overrides::default();
        state.update(&[(11, 258, 1)]);
        assert_eq!(key(&state, 2), None);
        state.update(&[(12, 2, 3), (13, 4, 5)]);
        assert_eq!(key(&state, 2), None);
        state.update(&[(12, 2, 3)]);
        assert_eq!(key(&state, 2), Some((12, 3)));
        state.start();
        state.update(&[(12, 2, 9)]);
        assert_eq!(key(&state, 2), Some((12, 3)));
        state.update(&[(12, 4, 9)]);
        assert_eq!(key(&state, 4), Some((12, 9)));
        assert_eq!(key(&state, 2), Some((12, 3)));
        state.start();
        assert_eq!(key(&state, 2), None);
    }

    #[test]
    fn beam_uses_one_signed_instance_and_the_second_word_as_selector() {
        let mut all = Overrides::default();
        all.set_words(&[-2]);
        assert_eq!(all.lookup_beam(4).unwrap().layer.key.instance, u64::MAX - 1);
        assert!(all.lookup(4).is_none());
        all.start();
        all.set_words(&[-1]);
        assert!(all.lookup_beam(4).is_none());
        let mut selected = Overrides::default();
        selected.set_words(&[51, 4, 2, 9]);
        assert_eq!(key(&selected, 2), Some(((4_u64 << 32) | 51, 9)));
        assert_eq!(selected.lookup_beam(4).unwrap().layer.key.instance, 51);
        assert!(selected.lookup_beam(2).is_none());
        selected.start();
        selected.update(&[((2_u64 << 32) | 65, 4, 6)]);
        assert_eq!(selected.lookup_beam(4).unwrap().layer.key.instance, 51);
        assert_eq!(selected.lookup_beam(2).unwrap().layer.key.instance, 65);
        selected.start();
        assert!(selected.lookup_beam(4).is_none());
    }

    #[test]
    fn duplicate_sets_are_applied_in_order_and_an_empty_image_is_not_a_reset() {
        let mut state = Overrides::default();
        state.update(&[(11, 2, 1), (12, 2, 3)]);
        assert_eq!(key(&state, 2), Some((12, 3)));
        state.update(&[(0, 2, 0), (23, 4, 8)]);
        assert_eq!(key(&state, 2), Some((0, 0)));
        assert_eq!(key(&state, 4), Some((23, 8)));
        state.update(&[(u64::MAX, 2, 0), (23, 4, 8)]);
        assert_eq!(key(&state, 2), None);
    }

    #[test]
    fn a_picture_that_is_drawn_later_reaches_the_effect_that_waits_for_it() {
        let late = [(); 2].map(|()| crate::windows::Late::default());
        let [shown, failed] = [0, 1].map(|i: usize| {
            let mut image = Image::texture(5, 0);
            image.layer.thumbnail_state = 1;
            image.late = Some(Arc::clone(&late[i]));
            image
        });
        let state = |image: &Image| {
            let packet = image.packet();
            (packet.image.thumbnail_state, packet.len)
        };
        assert_eq!([state(&shown), state(&failed)], [(1, 0); 2]);
        late[0].set(Some(Arc::from([1, 2, 3]))).unwrap();
        late[1].set(None).unwrap();
        assert_eq!([state(&shown), state(&failed)], [(2, 3), (4, 0)]);
    }

    #[test]
    fn thumbnails_are_separate_parameters_and_snapshots_outlive_changes() {
        let mut state = Overrides::default();
        let thumb = |instance| {
            Arc::new(Image {
                layer: UiImageV1 {
                    thumbnail_state: 2,
                    key: UiImageKeyV1 {
                        type_id: 1,
                        group: 77,
                        instance,
                    },
                    ..Default::default()
                },
                bytes: Some(Arc::from([instance as u8])),
                late: None,
            })
        };
        state.set_thumbnail(2, thumb(22));
        state.set_thumbnail(3, thumb(33));
        state.set_thumbnail(4, thumb(44));
        assert_eq!(key(&state, 3), None);
        state.update(&[(70, 1, 0)]);
        let held = state.lookup(2).unwrap();
        state.set_thumbnail(2, thumb(25));
        assert_eq!(key(&state, 2), Some((25, 77)));
        assert_eq!(key(&state, 4), Some((44, 77)));
        assert_eq!(key(&state, 1), Some((70, 0)));
        state.start();
        state.update(&[(71, 2, 11)]);
        assert_eq!(key(&state, 2), Some((71, 11)));
        state.set_thumbnail(2, thumb(77));
        assert_eq!(key(&state, 2), Some((77, 77)));
        drop(state);
        assert_eq!(held.bytes.as_deref(), Some(&[22][..]));
        assert_eq!(held.packet().len, 1);
    }
}
