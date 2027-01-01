//! Assets owned by the live world. A movie frame or a posed mesh can exist
//! before its key is present in any installed package.
use super::*;
use oh_render::preview::{prepare_mesh, PixelLayout};

pub(super) const LIVE_BIT: usize = 1 << (usize::BITS - 1);

pub(super) enum FrameModel {
    Catalog(AssetRef<ObjectModel>),
    Resident(Arc<ObjectModel>),
}

impl std::ops::Deref for FrameModel {
    type Target = ObjectModel;
    fn deref(&self) -> &ObjectModel {
        match self {
            Self::Catalog(model) => model,
            Self::Resident(model) => model,
        }
    }
}

pub enum MediaCommand<'a> {
    Preload,
    Painting {
        level: u32,
        size: [u32; 2],
        rgba: &'a [u8],
    },
    Video {
        size: [u32; 2],
        rgba: &'a [u8],
    },
    BurnedGlass,
    Sculpture {
        ice: bool,
        parameters: [f32; 4],
    },
    SculptureNormal,
    Model(&'a [u8]),
}

#[derive(Clone)]
enum Asset {
    Texture(Arc<LiveTexture>),
    Model(Arc<ObjectModel>),
}

#[derive(Clone)]
enum Input {
    Installed(Tgi),
    Live(TextureFrame, Arc<LiveTexture>),
}

struct LiveTexture {
    image: Arc<PreparedTexture>,
    level: Option<u32>,
    revealed: std::sync::OnceLock<Arc<PreparedTexture>>,
}

impl LiveTexture {
    fn displayed(&self, vfs: &Vfs, reveal: Option<Tgi>) -> &Arc<PreparedTexture> {
        let Some(level @ 0..=4) = self.level else {
            return &self.image;
        };
        self.revealed.get_or_init(|| {
            let mask = reveal.and_then(|key| {
                let source = vfs.find(&key)?;
                let data = vfs.read(&source).ok()?;
                oh_render::preview::prepare_texture(&data, false).ok()
            });
            Arc::new(revealed(&self.image, level, mask.as_ref()))
        })
    }
}

#[derive(Default, Clone)]
struct Surface {
    painting: Option<Input>,
    video: Option<Input>,
    burned_glass: bool,
    sculpture: Option<Input>,
    normal: Option<Tgi>,
    ice: bool,
    parameters: [u32; 4],
}

impl Surface {
    fn part(&self, lod: &ColorLod, index: usize) -> Option<&Input> {
        if index >= lod.colors.len() {
            return None;
        }
        if let Some(attr) = lod.media_parts.get(index) {
            if attr.video && self.video.is_some() {
                return self.video.as_ref();
            }
            if attr.painting && self.painting.is_some() {
                return self.painting.as_ref();
            }
        }
        lod.source_groups.get(index).copied().flatten()?;
        if self.sculpture.is_some() {
            return self.sculpture.as_ref();
        }
        // Some low LODs omit the external MATD reference and retain just
        // the untextured screen/canvas and the placement preset.
        let single = lod.colors.len() == 1;
        let free = |i: usize| {
            lod.source_groups.get(i).copied().flatten().is_some()
                && !lod.placement_diffuse.get(i).copied().unwrap_or(false)
                && lod.colors[i].is_empty()
        };
        if single || (free(index) && (0..lod.colors.len()).filter(|i| free(*i)).count() == 1) {
            if !lod.media_parts.iter().any(|p| p.video) && self.video.is_some() {
                return self.video.as_ref();
            }
            if !lod.media_parts.iter().any(|p| p.painting) {
                return self.painting.as_ref();
            }
        }
        None
    }
}

/// New resource rows are admitted atomically. A decode error never leaves
/// half a frame published, and an omitted command releases its old lease.
#[derive(Default)]
pub struct LiveMedia {
    previous: BTreeMap<u64, Asset>,
    next: BTreeMap<u64, Asset>,
    surfaces: BTreeMap<u64, Surface>,
    models: BTreeMap<Tgi, Arc<ObjectModel>>,
    replacements: BTreeMap<u64, Tgi>,
    requested: BTreeSet<Tgi>,
}

impl LiveMedia {
    pub fn push(
        &mut self,
        owner: u64,
        revision: u64,
        key: Tgi,
        command: MediaCommand<'_>,
    ) -> Result<()> {
        let cached = self
            .next
            .get(&revision)
            .or_else(|| self.previous.get(&revision));
        match command {
            MediaCommand::Preload => {
                self.requested.insert(key);
            }
            MediaCommand::Model(bytes) => {
                let model = match cached {
                    Some(Asset::Model(model)) => Arc::clone(model),
                    _ => Arc::new(decode_model(key, bytes)?),
                };
                self.next.insert(revision, Asset::Model(Arc::clone(&model)));
                self.models.insert(key, model);
                self.replacements.insert(owner, key);
            }
            MediaCommand::BurnedGlass => {
                self.surfaces.entry(owner).or_default().burned_glass = true;
            }
            MediaCommand::Sculpture { ice, parameters } => {
                if key.type_id != 0 {
                    let target = self.surfaces.entry(owner).or_default();
                    target.sculpture = Some(Input::Installed(key));
                    target.ice = ice;
                    target.parameters = parameters.map(f32::to_bits);
                }
            }
            MediaCommand::SculptureNormal => {
                self.surfaces.entry(owner).or_default().normal = Some(key);
            }
            MediaCommand::Painting { size, rgba, .. } | MediaCommand::Video { size, rgba } => {
                let stage = match command {
                    MediaCommand::Painting { level, .. } => Some(level.min(5)),
                    _ => None,
                };
                let input = if rgba.is_empty() {
                    Input::Installed(key)
                } else {
                    let texture = match cached {
                        Some(Asset::Texture(image)) => Arc::clone(image),
                        _ => Arc::new(LiveTexture {
                            image: Arc::new(image(size, rgba)?),
                            level: stage,
                            revealed: std::sync::OnceLock::new(),
                        }),
                    };
                    self.next
                        .insert(revision, Asset::Texture(Arc::clone(&texture)));
                    let frame = TextureFrame {
                        key,
                        index: LIVE_BIT | revision as usize,
                        linear: false,
                    };
                    Input::Live(frame, texture)
                };
                let target = self.surfaces.entry(owner).or_default();
                if stage.is_some() {
                    target.painting = Some(input);
                } else {
                    target.video = Some(input);
                }
            }
        }
        Ok(())
    }
}

fn image(size: [u32; 2], rgba: &[u8]) -> Result<PreparedTexture> {
    let [width, height] = size;
    let pitch = width.checked_mul(4).context("scene image pitch overflow")?;
    let bytes = u64::from(pitch) * u64::from(height);
    ensure!(
        bytes != 0 && bytes == rgba.len() as u64,
        "invalid scene image dimensions"
    );
    Ok(PreparedTexture {
        size,
        row_pitch: pitch,
        layout: PixelLayout::Rgba8,
        data: rgba.to_vec(),
    })
}

fn revealed(image: &PreparedTexture, level: u32, map: Option<&PreparedTexture>) -> PreparedTexture {
    // Painting uses the chosen channel as the fraction of canvas left
    // uncovered. Photo frames without RevealMap use a uniform fade.
    let mut data = image.data.clone();
    let [width, height] = image.size.map(|d| d as usize);
    let map = map.filter(|tex| tex.layout == PixelLayout::Rgba8 && !tex.size.contains(&0));
    for (i, pixel) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let canvas = match (level, map) {
            (0, _) => 255,
            (1..=4, Some(mask)) => {
                let [w, h] = mask.size.map(|d| d as usize);
                let x = ((i % width) * 2 + 1) * w / (width * 2);
                let y = ((i / width) * 2 + 1) * h / (height * 2);
                let index = y * mask.row_pitch as usize + 4 * x + level as usize - 1;
                u32::from(mask.data[index])
            }
            _ => 255 * 5u32.saturating_sub(level) / 5,
        };
        for channel in &mut pixel[..3] {
            let value = u32::from(*channel);
            *channel = ((value * (255 - canvas) + 255 * canvas + 127) / 255) as u8;
        }
    }
    PreparedTexture {
        size: image.size,
        row_pitch: image.row_pitch,
        layout: PixelLayout::Rgba8,
        data,
    }
}

fn decode_model(key: Tgi, bytes: &[u8]) -> Result<ObjectModel> {
    let graph = oh_formats::rcol::parse(bytes)?;
    let mut radius = 0f32;
    let mut lods = Vec::new();
    for lod in graph.lods()?.into_iter().filter(|lod| !lod.is_external()) {
        let raw = graph.decode_lod(&lod, |_| None::<Vec<u8>>)?;
        if raw.indices.is_empty() {
            continue;
        }
        let mesh = prepare_mesh(&raw)?;
        let count = mesh.parts.len();
        radius = radius.max(Vec3::from_array(mesh.center).length() + mesh.radius);
        lods.push(ColorLod {
            source: key,
            id: lods.len() as u32,
            key: Tgi {
                type_id: types::MLOD,
                ..key
            },
            distances: Some(lod.distances),
            source_groups: (0..count).map(Some).collect(),
            overlay_slots: Box::default(),
            media_parts: Box::default(),
            geometry_states: Box::default(),
            lit_room: None,
            glow: None,
            diffuse_uses: Default::default(),
            mesh,
            colors: vec![Vec::new(); count],
            fullbright_parts: Box::default(),
            fullbright_states: Vec::new(),
            particle_jets: Vec::new(),
            vertex_colors: Box::default(),
            placement_diffuse: vec![false; count],
            mirror_parts: Vec::new(),
            blends: Vec::new(),
            blend_states: Vec::new(),
            vertical_billboard: None,
        });
    }
    ensure!(
        !lods.is_empty(),
        "sculpture has no local renderable geometry"
    );
    Ok(ObjectModel {
        lods,
        radius,
        fade: None,
    })
}

#[derive(Default, Clone)]
pub(super) struct Bindings {
    assets: BTreeMap<u64, Asset>,
    surfaces: BTreeMap<u64, Surface>,
    models: BTreeMap<Tgi, Arc<ObjectModel>>,
    original: BTreeMap<u64, Tgi>,
    requested: BTreeSet<Tgi>,
    preloaded: BTreeMap<Tgi, Handle<ObjectImage>>,
}

impl Bindings {
    pub(super) fn prepare(&mut self, server: &AssetServer, frame: &mut ObjectFrame) {
        self.preloaded.retain(|key, _| self.requested.contains(key));
        for &key in &self.requested {
            self.preloaded
                .entry(key)
                .or_insert_with(|| server.load(key));
        }
        for (&key, model) in &self.models {
            frame
                .models
                .insert(key, FrameModel::Resident(Arc::clone(model)));
        }
    }

    fn input(&self, owner: Option<u64>, lod: &ColorLod, index: usize) -> Option<&Input> {
        self.surfaces.get(&owner?)?.part(lod, index)
    }

    pub(super) fn replacement(
        &self,
        owner: Option<u64>,
        lod: &ColorLod,
        index: usize,
    ) -> Option<Tgi> {
        match self.input(owner, lod, index)? {
            Input::Installed(key) => Some(*key),
            _ => None,
        }
    }

    pub(super) fn texture(
        &self,
        owner: Option<u64>,
        lod: &ColorLod,
        index: usize,
        vfs: &Vfs,
    ) -> Option<(TextureFrame, &Arc<PreparedTexture>)> {
        match self.input(owner, lod, index)? {
            Input::Live(key, image) => Some((
                *key,
                image.displayed(vfs, lod.media_parts.get(index).and_then(|p| p.reveal)),
            )),
            _ => None,
        }
    }
}

impl LotObjects {
    pub(super) fn surface(&self, placement: &Placement, lod: Tgi) -> materials::Surface {
        let mut surface = self.materials.surface(placement, lod);
        if let Some(guid) = placement.native_id {
            if let Some(target) = self.media.surfaces.get(&guid) {
                surface.burned_glass = target.burned_glass;
                surface.media = Some(guid);
                if let Some(Input::Installed(key)) = &target.sculpture {
                    surface.sculpture = Some((*key, target.ice, target.parameters));
                    surface.normal = target.normal;
                }
                if let Some(Input::Live(texture, _)) = &target.video {
                    surface.video = Some(texture.key);
                }
            }
        }
        surface
    }

    pub(in crate::lot_data) fn begin_scene_media(&self) -> LiveMedia {
        LiveMedia {
            previous: self.media.assets.clone(),
            ..Default::default()
        }
    }

    pub(in crate::lot_data) fn set_scene_media(&mut self, media: &LiveMedia) {
        let authored = self.placements.len() - self.created_count;
        for placement in &mut self.placements[..authored] {
            let Some(guid) = placement.native_id else {
                continue;
            };
            let next = if let Some(&key) = media.replacements.get(&guid) {
                self.media.original.entry(guid).or_insert(placement.key);
                key
            } else if let Some(key) = self.media.original.remove(&guid) {
                key
            } else {
                continue;
            };
            if next != placement.key {
                placement.key = next;
                placement.lod = None;
                self.switching_lods.remove(&placement.id);
            }
        }
        self.media.surfaces.clone_from(&media.surfaces);
        self.media.models.clone_from(&media.models);
        self.media.assets.clone_from(&media.next);
        self.media.requested.clone_from(&media.requested);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn painting_reveal_keeps_coverage_and_preserves_the_full_stage() -> Result<()> {
        let pixels = [0, 80, 250, 56];
        let full = image([1, 1], &pixels)?;
        let mask = image([1, 1], &[255, 200, 96, 20])?;
        assert_eq!(revealed(&full, 0, Some(&mask)).data, [255, 255, 255, 56]);
        for (index, &channel) in mask.data.iter().enumerate() {
            let sample = revealed(&full, index as u32 + 1, Some(&mask));
            assert_eq!(sample.data[0], channel);
            assert_eq!(sample.data[3], pixels[3]);
        }
        assert_eq!(revealed(&full, 5, None).data, pixels);
        assert!(image([2, 1], &pixels).is_err());
        Ok(())
    }
}
