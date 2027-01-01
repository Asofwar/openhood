use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use anyhow::{ensure, Context, Result};
use oh_assets::catalog::{visit_model_lods, Catalog};
use oh_dbpf::Tgi;
use oh_formats::{
    rcol::{
        self,
        modl::{CameraFade, FadeRange},
    },
    texture, types,
};
use oh_render::preview::{
    prepare_mesh, prepare_texture, PixelLayout, PreparedCube, PreparedMesh, PreparedTexture,
};
use oh_vfs::Vfs;

use crate::lot_data::installed::vegetation;

pub(crate) mod object_recipe;
mod thumbnail;
pub use thumbnail::load_thumbnail;
mod thumbnail_design;

/// One model search result.
pub struct CatalogItem {
    pub key: Tgi,
    pub name: String,
}

/// A model with selectable LODs using a shared set of images.
pub struct ModelPreview {
    pub model: Tgi,
    pub name: String,
    pub lods: Vec<PreviewLod>,
    pub images: Vec<PreparedTexture>,
    pub texture_keys: Vec<Tgi>,
}

/// One displayable mesh and its per-part image slots.
pub struct PreviewLod {
    pub id: u32,
    pub mesh: PreparedMesh,
    pub materials: Vec<Option<usize>>,
    /// Draw range indices that sample an environment probe instead of a diffuse texture.
    pub mirror_parts: Vec<usize>,
}

/// Device texture capabilities used to prepare compatible byte buffers.
#[derive(Clone, Copy)]
pub struct TextureOptions {
    pub bc: bool,
    pub max_dimension: u32,
}

/// Indexes names in the purchase catalog without decoding their models.
pub fn catalog_items(vfs: &Vfs, catalog: &Catalog<'_>) -> Result<Vec<CatalogItem>> {
    let mut items = Vec::new();
    for resource in vfs.iter_type(types::OBJD) {
        let key = resource.tgi();
        // A patch can remove an object, which leaves its key in the index.
        if vfs.is_removed(&resource)? {
            continue;
        }
        let (name, properties) = catalog.describe(key)?;
        if properties.in_buy_catalog() {
            items.push(CatalogItem { key, name });
        }
    }
    items.sort_by_cached_key(|item| (item.name.to_lowercase(), item.key));
    Ok(items)
}

/// Accepts the inspector's hexadecimal type, group and instance notation.
pub fn parse_key(query: &str) -> Option<Tgi> {
    let (kind, tail) = query.trim().split_once(':')?;
    let (group, instance) = tail.split_once(':')?;
    let hex = |value: &str| u64::from_str_radix(value, 16).ok();
    Some(Tgi {
        type_id: hex(kind)?.try_into().ok()?,
        group: hex(group)?.try_into().ok()?,
        instance: hex(instance)?,
    })
}

/// Prepares color-linked geometry from an OBJD, MODL or MLOD key.
pub fn load_preview(
    vfs: &Vfs,
    catalog: &Catalog<'_>,
    key: Tgi,
    options: TextureOptions,
) -> Result<ModelPreview> {
    let (model, name, lods) = load_geometry(vfs, catalog, key)?;
    Ok(prepare_preview(vfs, model, name, lods, options))
}

fn prepare_preview(
    vfs: &Vfs,
    model: Tgi,
    name: String,
    lods: Vec<ColorLod>,
    options: TextureOptions,
) -> ModelPreview {
    let mut preview = ModelPreview {
        model,
        name,
        lods: Vec::with_capacity(lods.len()),
        images: Vec::new(),
        texture_keys: Vec::new(),
    };
    let mut read_images = BTreeMap::new();
    for lod in lods {
        let materials = lod
            .colors
            .iter()
            .map(|keys| {
                keys.iter().find_map(|&key| {
                    find_texture(vfs, key, options, &mut read_images, &mut preview)
                })
            })
            .collect();
        preview.lods.push(PreviewLod {
            id: lod.id,
            mesh: lod.mesh,
            materials,
            mirror_parts: lod.mirror_parts,
        });
    }
    preview
}

pub(crate) struct ColorLod {
    /// Which MATD or MLOD group accepts a live scene input.
    pub media_parts: Box<[MediaPart]>,
    pub source: Tgi,
    pub id: u32,
    pub key: Tgi,
    /// Camera distances at which the model draws this LOD, when authored.
    pub distances: Option<[f32; 2]>,
    /// Authored groups with a color slot, in prepared part order.
    pub source_groups: Box<[Option<usize>]>,
    /// Groups with a diffuse overlay sampler in the minimum object profile.
    pub overlay_slots: Box<[Option<OverlaySlot>]>,
    pub mesh: PreparedMesh,
    /// Name of a geometry state, a part and what it draws in that state.
    pub geometry_states: Box<[(u32, usize, Range<u32>)]>,
    /// Materials of a room with baked light.
    pub lit_room: Option<Box<rcol::LitRoom>>,
    /// Parts that glow in some material state.
    pub glow: Option<Box<rcol::Glow>>,
    /// Factor and alpha test of the diffuse maps of lit parts.
    pub diffuse_uses: rcol::DiffuseUses,
    pub colors: Vec<Vec<Tgi>>,
    pub fullbright_parts: Box<[Option<PartFullBright>]>,
    /// Name of a material state, a part and how it is drawn unlit in that state.
    pub fullbright_states: Vec<(u32, usize, Option<PartFullBright>)>,
    pub particle_jets: Vec<rcol::ParticleJet>,
    pub vertex_colors: Box<[[f32; 3]]>,
    pub placement_diffuse: Vec<bool>,
    pub mirror_parts: Vec<usize>,
    /// Parts that mix with the scene instead of covering it.
    pub blends: Vec<(usize, rcol::Blend)>,
    /// Name of a material state, a part and how it mixes in that state. None is solid.
    pub blend_states: Vec<(u32, usize, Option<rcol::Blend>)>,
    pub vertical_billboard: Option<vegetation::VerticalBillboard>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct MediaPart {
    pub glass: bool,
    pub video: bool,
    pub painting: bool,
    pub reveal: Option<Tgi>,
}

impl MediaPart {
    fn from_mesh(mesh: &rcol::Mesh, index: usize) -> Self {
        let Some(part) = mesh.parts.get(index) else {
            return Self::default();
        };
        // The mesh name is FNV32, the external MATD instance FNV64.
        let matches = |name: &str| {
            let mut group = 0x811c_9dc5u32;
            let mut material = 0xcbf2_9ce4_8422_2325u64;
            for byte in name.bytes().map(|c| c.to_ascii_lowercase()) {
                group = group.wrapping_mul(0x0100_0193) ^ u32::from(byte);
                material = material.wrapping_mul(0x100_0000_01b3) ^ u64::from(byte);
            }
            part.name == group || part.materials.iter().any(|key| key.instance == material)
        };
        Self {
            glass: mesh.part_shader(index) == Some(0x81dd_204d),
            video: [
                "tvScreen",
                "tvScreenLOD",
                "tvScreen_LOD1",
                "tvScreenMesh",
                "tvScreenMesh1",
                "tvScreenMeshLOD",
                "tvScreenMeshLOD1",
                "tvScreen1",
                "tvScreen2",
                "monitorScreen",
            ]
            .into_iter()
            .any(matches),
            painting: matches("Painting")
                || matches("PaintingCanvas")
                || matches("photoReveal")
                || matches("frameReveal")
                || mesh.part_shader(index) == Some(0xaa49_5821),
            // RevealMap stores the intermediate canvas stages, one per channel.
            reveal: part
                .textures
                .iter()
                .find(|binding| binding.parameter == 0xf3f2_2ac4)
                .map(|binding| binding.texture),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct OverlaySlot {
    pub authored: Option<Tgi>,
}

impl OverlaySlot {
    fn from_part(mesh: &rcol::Mesh, part: usize) -> Option<Self> {
        const PHONG: u32 = 0xb910_5a6d;
        const PHONG_ALPHA: u32 = 0xfc5f_c212;
        const LARGE_OBJECT_BODY: u32 = 0x8144_00db;
        const LARGE_OBJECT_FLOOR: u32 = 0xc327_9d7b;
        const COUNTERS: u32 = 0xa417_2f62;
        match mesh.part_shader(part)? {
            PHONG
            | PHONG_ALPHA
            | LARGE_OBJECT_BODY
            | LARGE_OBJECT_FLOOR
            | rcol::RUG_SHADER
            | COUNTERS => Some(Self {
                authored: mesh.part_overlays.get(part).copied().flatten(),
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PartFullBright {
    pub texture: Tgi,
    pub tint_scale: Option<[f32; 3]>,
    pub bloom_factor: f32,
    pub alpha_threshold: Option<f32>,
}

impl PartFullBright {
    /// None for a material that adds nothing to the lit path.
    fn new(material: &rcol::FullBrightMaterial) -> Option<Self> {
        let (tint_scale, bloom_factor) = (material.tint(), material.bloom_factor.unwrap_or(0.));
        (tint_scale.is_some() || bloom_factor > 0.).then_some(Self {
            texture: material.diffuse?,
            tint_scale,
            bloom_factor,
            alpha_threshold: material
                .alpha_threshold
                .filter(|value| value.is_finite() && *value != 0.),
        })
    }
}

impl ColorLod {
    /// How a part is drawn unlit while its model is in a named material state.
    pub(crate) fn fullbright(&self, part: usize, state: Option<u32>) -> Option<PartFullBright> {
        let mut states = self.fullbright_states.iter();
        match states.find(|row| Some(row.0) == state && row.1 == part) {
            Some(row) => row.2,
            None => self.fullbright_parts.get(part).copied().flatten(),
        }
    }
}

/// Resolves and decodes the installed default specular cubemap within the given byte budget.
pub fn load_default_specular_probe(
    vfs: &Vfs,
    max_dimension: u32,
    budget: u64,
) -> Result<(PreparedCube, u64)> {
    load_dds_cube(
        vfs,
        max_dimension,
        budget,
        0x63e8_ea4e_fee3_e05d,
        "DefaultSpecProbe",
    )
}

/// Resolves and decodes the installed CAS diffuse cubemap within the given byte budget.
pub fn load_default_diffuse_probe(
    vfs: &Vfs,
    max_dimension: u32,
    budget: u64,
) -> Result<(PreparedCube, u64)> {
    load_dds_cube(
        vfs,
        max_dimension,
        budget,
        0x57c5_fb33_dafa_7da4,
        "CASDiffuseProbe",
    )
}

/// Resolves and decodes the installed sky reflection placeholder within the given byte budget.
pub fn load_sky_reflection_placeholder(
    vfs: &Vfs,
    max_dimension: u32,
    budget: u64,
) -> Result<(PreparedCube, u64)> {
    load_dds_cube(
        vfs,
        max_dimension,
        budget,
        0x29de_24ba_774f_63ee,
        "WaterSkyBoxReflectionPlaceholder",
    )
}

pub(crate) fn load_dds_cube(
    vfs: &Vfs,
    max_dimension: u32,
    budget: u64,
    instance: u64,
    name: &str,
) -> Result<(PreparedCube, u64)> {
    let key = Tgi {
        type_id: types::DDS,
        group: 0,
        instance,
    };
    let resource = vfs
        .get(&key)
        .with_context(|| format!("missing {name} DDS"))?;
    let data = vfs.read(&resource)?;
    let source = texture::parse(&data)?;
    ensure!(source.face_count() == 6, "{name} needs six DDS faces");
    let mut byte_count = 0u64;
    for mip in source.mips() {
        let (width, height) = mip.dimensions();
        ensure!(
            width == height && width <= max_dimension,
            "invalid {name} dimensions"
        );
        let level = (u64::from(width) * u64::from(height))
            .checked_mul(6 * 4)
            .with_context(|| format!("{name} size overflow"))?;
        byte_count = byte_count
            .checked_add(level)
            .with_context(|| format!("{name} size overflow"))?;
    }
    ensure!(byte_count < budget, "{name} exceeds the texture budget");
    let mut faces = std::array::from_fn(|_| Vec::with_capacity(source.mips().len()));
    for (ordinal, face) in faces.iter_mut().enumerate() {
        for (level, mip) in source.mips().iter().enumerate() {
            let (width, height) = mip.dimensions();
            face.push(PreparedTexture {
                size: [width, height],
                row_pitch: width
                    .checked_mul(4)
                    .with_context(|| format!("{name} row overflow"))?,
                layout: PixelLayout::Rgba8,
                data: source.to_rgba8_face(ordinal, level)?,
            });
        }
    }
    Ok((PreparedCube { faces }, byte_count))
}

/// Reads all visible levels of a model for a view of that model alone. Fails for a
/// plant without a picture, since only a lot draws grown plants.
pub(crate) fn load_geometry(
    vfs: &Vfs,
    catalog: &Catalog<'_>,
    key: Tgi,
) -> Result<(Tgi, String, Vec<ColorLod>)> {
    let (model, name, mut lods, _) = load_placed_geometry(vfs, catalog, key)?;
    lods.retain(|lod| {
        let plant = lod.vertical_billboard.as_ref();
        plant.is_none_or(|plant| !plant.frames.is_empty())
    });
    ensure!(
        !lods.is_empty(),
        "SpeedTree model {model} has no baked vertical billboard"
    );
    Ok((model, name, lods))
}

/// [`load_geometry`] that also returns plants without a picture and how the model
/// fades in front of the camera.
pub(crate) fn load_placed_geometry(
    vfs: &Vfs,
    catalog: &Catalog<'_>,
    key: Tgi,
) -> Result<(Tgi, String, Vec<ColorLod>, Option<CameraFade>)> {
    let (name, models, presets) = if key.type_id == types::OBJD {
        let (name, object) = catalog.describe(key)?;
        let mut models = match object.model_link {
            Some(link) => catalog.model_keys(link),
            None => Vec::new(),
        };
        if let Some(tree) = object.speedtree.filter(|tree| !models.contains(tree)) {
            models.push(tree);
        }
        let mut seen = BTreeSet::new();
        let presets: Vec<_> = object
            .materials
            .into_iter()
            .flat_map(|material| material.diffuse)
            .filter(|key| seen.insert(*key))
            .collect();
        (name, models, presets)
    } else {
        (key.to_string(), catalog.model_keys(key), Vec::new())
    };
    let mut selected_model = key;
    let mut lods = Vec::new();
    let mut seen_lods = BTreeSet::new();
    let mut last_error = None;
    let mut fade = None;
    for model in models {
        if matches!(model.type_id, types::SPT2 | oh_formats::speedtree::SPT) {
            // Direct catalog _SPT links use the same authored billboard bounds as SPT2 links.
            let model = Tgi {
                type_id: types::SPT2,
                ..model
            };
            match vegetation::load(vfs, model) {
                Ok(lod) if seen_lods.insert(lod.key) => {
                    if lods.is_empty() {
                        selected_model = model;
                    }
                    lods.push(lod);
                }
                Ok(_) => {}
                Err(error) => last_error = Some(error),
            }
            continue;
        }
        let visited = visit_model_lods(vfs, model, |lod| {
            if lod.is_shadow() || lod.mesh.indices.is_empty() || !seen_lods.insert(lod.key) {
                return;
            }
            let Ok(mut mesh) = prepare_mesh(&lod.mesh) else {
                return;
            };
            let geometry_states = lod
                .mesh
                .geometry_states
                .iter()
                .filter_map(|state| {
                    let range = mesh.append_triangles(&state.indices).ok()?;
                    Some((state.name, state.part, range))
                })
                .collect();
            let accepts_preset = |index| {
                !matches!(
                    lod.mesh.part_shader(index),
                    Some(
                        rcol::FLAT_MIRROR_SHADER
                            | rcol::DROP_SHADOW_SHADER
                            | rcol::PARTICLE_JET_SHADER
                            | rcol::PRECIPITATION_SHADER
                    )
                )
            };
            let mirror_parts = (0..mesh.parts.len())
                .filter(|&index| lod.mesh.part_shader(index) == Some(rcol::FLAT_MIRROR_SHADER))
                .collect();
            let source_groups = lod
                .mesh
                .part_groups
                .iter()
                .enumerate()
                .map(|(part, &group)| accepts_preset(part).then_some(group))
                .collect();
            let overlay_slots = (0..mesh.parts.len())
                .map(|part| OverlaySlot::from_part(&lod.mesh, part))
                .collect();
            let fullbright_parts: Box<[_]> = (0..mesh.parts.len())
                .map(|index| PartFullBright::new(lod.mesh.part_full_bright.get(index)?.as_ref()?))
                .collect();
            let fullbright_parts = if fullbright_parts.iter().any(Option::is_some) {
                fullbright_parts
            } else {
                Box::default()
            };
            let states = lod.mesh.full_bright_states.iter();
            let fullbright_states: Vec<_> = states
                .map(|(name, part, state)| {
                    let state = state.as_ref().and_then(PartFullBright::new);
                    (*name, *part, state)
                })
                .collect();
            if lods.is_empty() {
                selected_model = model;
            }
            let material_diffuse = |part: &rcol::MeshPart| {
                part.textures
                    .iter()
                    .find(|binding| binding.parameter == rcol::DIFFUSE_MAP)
                    .map(|binding| binding.texture)
            };
            let material_recipes: BTreeSet<_> = lod
                .mesh
                .parts
                .iter()
                .enumerate()
                .filter(|(index, _)| accepts_preset(*index))
                .map(|(_, part)| part)
                .filter_map(material_diffuse)
                .filter(|key| key.type_id == types::TXTC)
                .collect();
            let mut placement_diffuse: Vec<_> = lod
                .mesh
                .parts
                .iter()
                .enumerate()
                .map(|(index, part)| {
                    accepts_preset(index)
                        && material_recipes.len() == 1
                        && material_diffuse(part).is_some_and(|key| key.type_id == types::TXTC)
                })
                .collect();
            placement_diffuse.resize(mesh.parts.len(), false);
            let mut colors: Vec<Vec<_>> = lod
                .mesh
                .parts
                .iter()
                .enumerate()
                .map(|(index, part)| {
                    if mesh.has_plain_color(index) {
                        return Vec::new();
                    }
                    part_textures(lod.mesh.part_shader(index), &part.textures, &presets)
                })
                .collect();
            colors.resize_with(mesh.parts.len(), Vec::new);
            // A jet owns its atlas. A preset or another group's diffuse map
            // must never replace the jet, even when they share one model.
            for jet in &lod.mesh.particle_jets {
                colors[jet.part] = jet.material.texture.into_iter().collect();
            }
            let media_parts = (0..mesh.parts.len())
                .map(|part| MediaPart::from_mesh(&lod.mesh, part))
                .collect();
            let vertex_colors = if fullbright_parts
                .iter()
                .chain(fullbright_states.iter().map(|state| &state.2))
                .flatten()
                .any(|part| part.tint_scale.is_some())
            {
                lod.mesh.vertex_colors.into_boxed_slice()
            } else {
                Box::default()
            };
            lods.push(ColorLod {
                media_parts,
                source: model,
                id: lod.id,
                key: lod.key,
                distances: lod.distances,
                source_groups,
                overlay_slots,
                mesh,
                geometry_states,
                lit_room: lod.mesh.lit_room,
                glow: lod.mesh.glow,
                diffuse_uses: lod.mesh.diffuse_uses,
                colors,
                fullbright_parts,
                fullbright_states,
                particle_jets: lod.mesh.particle_jets,
                vertex_colors,
                placement_diffuse,
                mirror_parts,
                blends: lod.mesh.blends,
                blend_states: lod.mesh.blend_states,
                vertical_billboard: None,
            });
        });
        match visited {
            Ok(Some(found)) => {
                // A range that some model names counts before none.
                if (fade.as_ref()).is_none_or(|fade: &CameraFade| fade.range == FadeRange::Unset) {
                    fade = Some(found);
                }
            }
            Ok(None) => {}
            Err(error) => last_error = Some(error),
        }
    }
    if lods.is_empty() {
        return Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no usable geometry")))
            .with_context(|| format!("cannot open {key}"));
    }
    lods.sort_by_key(|lod| lod.id);
    Ok((selected_model, name, lods, fade))
}

fn part_textures(
    shader: Option<u32>,
    bindings: &[rcol::TextureBinding],
    presets: &[Tgi],
) -> Vec<Tgi> {
    let textures = |parameter| {
        bindings
            .iter()
            .filter(move |binding| binding.parameter == parameter)
            .map(|binding| binding.texture)
    };
    match shader {
        Some(rcol::FLAT_MIRROR_SHADER) => Vec::new(),
        // A missing atlas cannot be replaced with the object's color preset.
        Some(rcol::DROP_SHADOW_SHADER) => textures(rcol::DROP_SHADOW_ATLAS).take(1).collect(),
        Some(rcol::GLASS_FOR_RABBIT_HOLES_SHADER) => Vec::new(),
        // Neither has a place for the preset: without a map they are a plain colour.
        Some(rcol::GLASS_FOR_OBJECTS_SHADER | rcol::ADDITIVE_SHADER) => {
            textures(rcol::DIFFUSE_MAP).collect()
        }
        _ => textures(rcol::DIFFUSE_MAP)
            .chain(presets.iter().copied())
            .collect(),
    }
}

fn find_texture(
    vfs: &Vfs,
    key: Tgi,
    options: TextureOptions,
    read: &mut BTreeMap<Tgi, Option<usize>>,
    preview: &mut ModelPreview,
) -> Option<usize> {
    *read.entry(key).or_insert_with(|| {
        let texture = read_texture(vfs, key, options).ok()?;
        let index = preview.images.len();
        preview.images.push(texture);
        preview.texture_keys.push(key);
        Some(index)
    })
}

pub(crate) fn read_texture(
    vfs: &Vfs,
    key: Tgi,
    options: TextureOptions,
) -> Result<PreparedTexture> {
    let entry = vfs
        .find(&key)
        .with_context(|| format!("missing color texture {key}"))?;
    let bytes = vfs.read(&entry)?;
    match key.type_id {
        types::TXTC => object_recipe::compose(vfs, &bytes, options),
        types::ANIM => decode_image(
            oh_formats::animated_texture::parse(&bytes)?.first_frame(),
            options,
        ),
        _ => decode_image(&bytes, options),
    }
}

pub(crate) fn decode_image(bytes: &[u8], options: TextureOptions) -> Result<PreparedTexture> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        use image::{ImageFormat, ImageReader, Limits};
        let mut reader = ImageReader::with_format(std::io::Cursor::new(bytes), ImageFormat::Png);
        let mut limits = Limits::default();
        limits.max_image_width = Some(options.max_dimension);
        limits.max_image_height = limits.max_image_width;
        reader.limits(limits);
        let rgba = reader.decode()?.into_rgba8();
        return Ok(PreparedTexture {
            size: [rgba.width(), rgba.height()],
            row_pitch: rgba.width() * 4,
            layout: PixelLayout::Rgba8,
            data: rgba.into_raw(),
        });
    }
    let texture = prepare_texture(bytes, options.bc)?;
    ensure!(
        texture
            .size
            .iter()
            .all(|&size| size <= options.max_dimension),
        "texture exceeds the GPU limit"
    );
    Ok(texture)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use oh_vfs::GameInstall;

    use super::*;

    #[test]
    fn shadow_uses_only_its_atlas_even_when_a_diffuse_and_preset_exist() {
        let key = |instance| Tgi {
            type_id: types::DDS,
            group: 0,
            instance,
        };
        let bindings = [
            rcol::TextureBinding {
                parameter: rcol::DIFFUSE_MAP,
                texture: key(1),
            },
            rcol::TextureBinding {
                parameter: rcol::DROP_SHADOW_ATLAS,
                texture: key(2),
            },
        ];
        let shadow = Some(rcol::DROP_SHADOW_SHADER);
        assert_eq!(part_textures(shadow, &bindings, &[key(3)]), [key(2)]);
        assert!(part_textures(shadow, &bindings[..1], &[key(3)]).is_empty());
        assert_eq!(part_textures(None, &bindings, &[key(3)]), [key(1), key(3)]);
        assert!(part_textures(Some(rcol::FLAT_MIRROR_SHADER), &bindings, &[key(3)]).is_empty());
    }

    #[test]
    fn glass_and_glows_never_take_the_design_of_the_object() {
        let [map, preset] = [1, 2].map(|instance| Tgi {
            type_id: types::DDS,
            group: 0,
            instance,
        });
        let own = [rcol::TextureBinding {
            parameter: rcol::DIFFUSE_MAP,
            texture: map,
        }];
        for shader in [rcol::GLASS_FOR_OBJECTS_SHADER, rcol::ADDITIVE_SHADER] {
            assert_eq!(part_textures(Some(shader), &own, &[preset]), [map]);
            assert_eq!(part_textures(Some(shader), &[], &[preset]), []);
        }
        let pane = Some(rcol::GLASS_FOR_RABBIT_HOLES_SHADER);
        assert_eq!(part_textures(pane, &own, &[preset]), []);
        let alpha = Some(rcol::PHONG_ALPHA_SHADER);
        assert_eq!(part_textures(alpha, &own, &[preset]), [map, preset]);
    }

    /// An object without a picture has no model in the game, is a character or
    /// a plant that only a lot draws, or its materials name no color map.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
    fn catalog_objects_without_a_texture_have_none_in_the_game() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let install = GameInstall::discover(&PathBuf::from(root))?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let catalog = Catalog::new(&vfs, 0)?;
        let items = catalog_items(&vfs, &catalog)?;
        let exists = |key: &Tgi| vfs.find(key).is_some();
        let reason = |key: Tgi| -> Result<Option<&'static str>> {
            let lods = match load_geometry(&vfs, &catalog, key) {
                Ok((_, _, lods)) => lods,
                Err(error) => {
                    let (_, object) = catalog.describe(key)?;
                    let link = object.model_link;
                    let models = link.map_or_else(Vec::new, |link| catalog.model_keys(link));
                    if !models.iter().any(exists) {
                        return Ok(Some("no model"));
                    }
                    ensure!(
                        load_placed_geometry(&vfs, &catalog, key).is_ok(),
                        "{key}: {error:#}"
                    );
                    return Ok(Some("grown plant"));
                }
            };
            if lods[0].colors.iter().flatten().any(exists) {
                return Ok(None);
            }
            let mut named = BTreeSet::new();
            let mut black = true;
            visit_model_lods(&vfs, lods[0].source, |lod| {
                if lod.key == lods[0].key {
                    let bindings = lod.mesh.parts.iter().flat_map(|part| &part.textures);
                    let maps = bindings.filter(|map| map.parameter == rcol::DIFFUSE_MAP);
                    named.extend(maps.map(|map| map.texture));
                    let colors = &lod.mesh.plain_colors;
                    black &= colors.len() == lod.mesh.parts.len()
                        && colors.iter().all(|&(_, color)| color == [0.; 3]);
                }
            })?;
            ensure!(named.is_empty(), "{key} lacks its textures {named:?}");
            Ok(Some(if black { "black" } else { "plain color" }))
        };
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || -> Result<BTreeMap<&str, usize>> {
            let mut counts = BTreeMap::new();
            while let Some(item) =
                items.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
            {
                if let Some(reason) = reason(item.key)? {
                    println!("{} {}: {reason}", item.key, item.name);
                    *counts.entry(reason).or_default() += 1;
                }
            }
            Ok(counts)
        };
        let mut counts = BTreeMap::new();
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8).map(|_| scope.spawn(work)).collect();
            for worker in workers {
                for (reason, count) in worker.join().expect("a worker panicked")? {
                    *counts.entry(reason).or_insert(0) += count;
                }
            }
            anyhow::Ok(())
        })?;
        println!("{} objects, without a texture {counts:?}", items.len());
        // The ball that marks rooms, lots and islands.
        assert!(counts.get("black").is_some_and(|&count| count >= 10));
        assert!(counts.values().sum::<usize>() * 100 < items.len());
        Ok(())
    }

    /// The bench and the nectar rack have a coloured part beside those with the
    /// design of the object, the marker of the fog has no image at all.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
    fn installed_parts_without_a_map_do_not_take_the_design_of_their_object() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let install = GameInstall::discover(&PathBuf::from(root))?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let catalog = Catalog::new(&vfs, 0)?;
        for (group, instance, plain) in [
            (0, 0x060d, 0),
            (0x0800_0000, 0x0098_96ed, 3),
            (0, 0x0098_9ed8, 0),
        ] {
            let key = Tgi {
                type_id: types::OBJD,
                group,
                instance,
            };
            let (_, _, lods) = load_geometry(&vfs, &catalog, key)?;
            for (part, colors) in lods[0].colors.iter().enumerate() {
                assert_eq!(colors.is_empty(), part == plain, "{key} part {part}");
                assert_eq!(lods[0].mesh.has_plain_color(part), part == plain);
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with ParticleJet models"]
    fn installed_particle_jet_defaults_and_texture_bindings() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let install = GameInstall::discover(&PathBuf::from(root))?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let catalog = Catalog::new(&vfs, 0)?;
        let mut textures = BTreeSet::new();
        let mut parts = 0;
        let mut lods = 0;
        for kind in [types::MLOD, types::MODL] {
            for resource in vfs.iter_type(kind) {
                let bytes = match vfs.read(&resource) {
                    Ok(bytes) => bytes,
                    Err(e)
                        if matches!(
                            e.downcast_ref::<oh_dbpf::DbpfError>(),
                            Some(oh_dbpf::DbpfError::NoResourceStream(_))
                        ) =>
                    {
                        continue
                    }
                    Err(e) => return Err(e),
                };
                let Ok(graph) = rcol::parse(&bytes) else {
                    continue;
                };
                if !graph.chunks.iter().any(|chunk| {
                    chunk.has_tag(b"MATD")
                        && chunk.data.get(12..16)
                            == Some(rcol::PARTICLE_JET_SHADER.to_le_bytes().as_slice())
                }) {
                    continue;
                }
                let mesh = graph.decode_mesh()?;
                for jet in &mesh.particle_jets {
                    assert_eq!(mesh.part_shader(jet.part), Some(rcol::PARTICLE_JET_SHADER));
                    assert!(jet.material.timeline[0] > 0.);
                    let range = mesh.parts[jet.part].indices.clone();
                    assert!(mesh.indices[range].iter().all(|&i| i
                        .checked_sub(jet.first_vertex)
                        .is_some_and(|j| (j as usize) < jet.vertices.len())));
                    textures.extend(
                        [jet.material.texture, jet.material.ramp]
                            .into_iter()
                            .flatten(),
                    );
                    parts += 1;
                }
                for lod in load_geometry(&vfs, &catalog, resource.tgi())?.2 {
                    for jet in lod.particle_jets {
                        assert_eq!(
                            lod.colors[jet.part].as_slice(),
                            jet.material.texture.as_slice()
                        );
                        assert!(!lod.placement_diffuse[jet.part]);
                        assert!(lod.source_groups[jet.part].is_none());
                        lods += 1;
                    }
                }
            }
        }
        assert!(parts > 0 && lods > 0 && !textures.is_empty());
        for &key in &textures {
            read_texture(
                &vfs,
                key,
                TextureOptions {
                    bc: false,
                    max_dimension: 4096,
                },
            )?;
        }
        eprintln!(
            "{parts} jet parts, {lods} draws across loaded LODs, {} textures",
            textures.len()
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_SAVED_LOT_NHD, OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
    fn saved_direct_speedtree_models_use_their_authored_billboards() -> Result<()> {
        let path = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .with_context(|| format!("missing {name}"))
        };
        let game = path("OPENHOOD_GAME_DIR")?;
        let user = path("OPENHOOD_USER_DIR")?;
        let nhd = path("OPENHOOD_SAVED_LOT_NHD")?;
        let install = GameInstall::discover_with_user_content(&game, Some(&user))?;
        let mut sources = install.sources().to_vec();
        sources.push(oh_vfs::Source::new(
            user.join("InstalledWorlds/Aurora Skies.world"),
            -1,
        ));
        sources.push(oh_vfs::Source::new(&nhd, 0));
        let vfs = Vfs::new(sources)?;
        let catalog = Catalog::new(&vfs, 0)?;
        let imported = crate::lot_data::installed::read_lot(
            &nhd,
            "D063545B:00000000:AE66005049690AF0".parse()?,
        )?;
        let keys: BTreeSet<_> = imported
            .spec
            .objects
            .into_iter()
            .map(|object| object.model.0)
            .collect();
        let mut ready = 0;
        let mut unbaked = 0;
        for key in keys.into_iter().filter(|key| key.type_id == types::OBJD) {
            let (_, object) = catalog.describe(key)?;
            let models = object
                .model_link
                .map_or_else(Vec::new, |link| catalog.model_keys(link));
            let [spt] = models.as_slice() else { continue };
            if spt.type_id != oh_formats::speedtree::SPT {
                continue;
            }
            let source = vfs.get(spt).with_context(|| format!("missing {spt}"))?;
            let atlas = oh_formats::speedtree::billboard(&vfs.read(&source)?, spt.group)?;
            if let Some(atlas) = atlas {
                let (model, _, lods) = load_geometry(&vfs, &catalog, key)?;
                assert_eq!(
                    model,
                    Tgi {
                        type_id: types::SPT2,
                        ..*spt
                    }
                );
                let [lod] = lods.as_slice() else {
                    anyhow::bail!("expected the one authored billboard for {key}");
                };
                let billboard = lod
                    .vertical_billboard
                    .as_ref()
                    .context("missing authored billboard")?;
                assert_eq!(billboard.frames, atlas.frames);
                assert_eq!(lod.colors, [vec![atlas.texture]]);
                let image = read_texture(
                    &vfs,
                    atlas.texture,
                    TextureOptions {
                        bc: false,
                        max_dimension: 4096,
                    },
                )?;
                assert!(!image.data.is_empty());
                ready += 1;
            } else {
                let Err(error) = load_geometry(&vfs, &catalog, key) else {
                    anyhow::bail!("unexpected baked billboard for {key}");
                };
                assert!(format!("{error:#}").contains("has no baked vertical billboard"));
                unbaked += 1;
            }
        }
        assert_eq!((ready, unbaked), (14, 25));
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR pointing to an installed game"]
    fn the_head_lamps_of_installed_cars_have_a_state_without_light() -> Result<()> {
        // FNV32 of `carLightsOff`, the state that Car.TurnHeadlightsOff selects.
        const LIGHTS_OFF: u32 = 0xe4af_52c1;
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let install = GameInstall::discover(&PathBuf::from(root))?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let catalog = Catalog::new(&vfs, 0)?;
        let model = Tgi {
            type_id: types::MODL,
            group: 0x0000_0001,
            instance: 0x0000_0000_0002_04a1,
        };
        let (_, _, lods) = load_geometry(&vfs, &catalog, model)?;
        for lod in lods {
            let lamps: Vec<_> = (0..lod.mesh.parts.len())
                .filter(|&part| lod.fullbright(part, None).is_some())
                .collect();
            assert!(!lamps.is_empty(), "{}", lod.key);
            for part in lamps {
                assert!(lod.fullbright(part, Some(LIGHTS_OFF)).is_none());
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR pointing to a base-game installation"]
    fn installed_fullbright_materials_reach_both_visual_lods() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let install = GameInstall::discover(&PathBuf::from(root))?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let catalog = Catalog::new(&vfs, 0)?;

        for (instance, expected, has_vertex_colors) in
            [(0x00ed_a81a, 1.0, false), (0x003f_296f, 0.33, true)]
        {
            let model = Tgi {
                type_id: types::MODL,
                group: 1,
                instance,
            };
            let (_, _, lods) = load_geometry(&vfs, &catalog, model)?;
            assert_eq!(lods.len(), 2, "{model}");
            for lod in lods {
                assert_eq!(
                    lod.fullbright_parts.len(),
                    lod.mesh.parts.len(),
                    "{}",
                    lod.key
                );
                assert_eq!(
                    lod.vertex_colors.len(),
                    if has_vertex_colors {
                        lod.mesh.vertices.len()
                    } else {
                        0
                    },
                    "{} COLOR0 layout",
                    lod.key
                );
                let source = lod.fullbright_parts
                    .iter()
                    .enumerate()
                    .find_map(|(index, part)| {
                        part.filter(|part| {
                            (part.bloom_factor - expected).abs() <= 1e-5
                                && part.tint_scale == Some([1.; 3])
                                && part.alpha_threshold == Some(1.)
                                && lod.colors[index].contains(&part.texture)
                                && !lod.mesh.parts[index].is_empty()
                        }).map(|part| part.texture)
                    })
                    .with_context(|| format!(
                        "{model} visual LOD {} has no draw part with BloomFactor {expected} and alpha threshold 1",
                        lod.id
                    ))?;
                let image = read_texture(
                    &vfs,
                    source,
                    TextureOptions {
                        bc: false,
                        max_dimension: 4096,
                    },
                )
                .with_context(|| {
                    format!(
                        "decode {model} visual LOD {} FullBright source {source}",
                        lod.id
                    )
                })?;
                assert_eq!(image.layout, PixelLayout::Rgba8);
                assert!(
                    image
                        .data
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|pixel| pixel[3] == u8::MAX),
                    "{model} visual LOD {} source {source} has no texel at alpha threshold 1",
                    lod.id
                );
            }
        }
        Ok(())
    }
}
