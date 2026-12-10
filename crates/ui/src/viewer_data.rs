use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use oh_assets::catalog::{visit_model_lods, Catalog};
use oh_dbpf::Tgi;
use oh_formats::{rcol, texture, types};
use oh_render::preview::{
    prepare_mesh, prepare_texture, PixelLayout, PreparedCube, PreparedMesh, PreparedTexture,
};
use oh_vfs::Vfs;

use crate::lot_data::installed::vegetation;

pub(crate) mod object_recipe;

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
    Ok(preview)
}

pub(crate) struct ColorLod {
    pub source: Tgi,
    pub id: u32,
    pub key: Tgi,
    pub mesh: PreparedMesh,
    pub colors: Vec<Vec<Tgi>>,
    pub fullbright_parts: Box<[Option<PartFullBright>]>,
    pub vertex_colors: Box<[[f32; 3]]>,
    pub placement_diffuse: Vec<bool>,
    pub mirror_parts: Vec<usize>,
    pub vertical_billboard: Option<vegetation::VerticalBillboard>,
}

#[derive(Clone, Copy)]
pub(crate) struct PartFullBright {
    pub texture: Tgi,
    pub tint_scale: Option<[f32; 3]>,
    pub bloom_factor: f32,
    pub alpha_threshold: Option<f32>,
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
pub(crate) fn load_default_diffuse_probe(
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

fn load_dds_cube(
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

pub(crate) fn load_geometry(
    vfs: &Vfs,
    catalog: &Catalog<'_>,
    key: Tgi,
) -> Result<(Tgi, String, Vec<ColorLod>)> {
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
        if let Err(error) = visit_model_lods(vfs, model, |lod| {
            if lod.is_shadow() || lod.mesh.indices.is_empty() || !seen_lods.insert(lod.key) {
                return;
            }
            let Ok(mesh) = prepare_mesh(&lod.mesh) else {
                return;
            };
            let is_mirror = |index| lod.mesh.part_shader(index) == Some(rcol::FLAT_MIRROR_SHADER);
            let mirror_parts = (0..mesh.parts.len())
                .filter(|&index| is_mirror(index))
                .collect();
            let fullbright_parts: Box<[_]> = (0..mesh.parts.len())
                .map(|index| {
                    let texture = lod.mesh.part_full_bright_texture(index)?;
                    let bloom_factor = lod.mesh.part_bloom_factor(index).unwrap_or_default();
                    let tint_scale = lod.mesh.part_full_bright_tint(index);
                    let alpha_threshold = lod
                        .mesh
                        .part_full_bright_alpha_threshold(index)
                        .filter(|value| value.is_finite() && *value != 0.);
                    (tint_scale.is_some() || bloom_factor > 0.).then_some(PartFullBright {
                        texture,
                        tint_scale,
                        bloom_factor,
                        alpha_threshold,
                    })
                })
                .collect();
            let fullbright_parts = if fullbright_parts.iter().any(Option::is_some) {
                fullbright_parts
            } else {
                Box::default()
            };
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
                .filter(|(index, _)| !is_mirror(*index))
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
                    !is_mirror(index)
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
                    if is_mirror(index) {
                        return Vec::new();
                    }
                    part.textures
                        .iter()
                        .filter(|binding| binding.parameter == rcol::DIFFUSE_MAP)
                        .map(|binding| binding.texture)
                        .chain(presets.iter().copied())
                        .collect()
                })
                .collect();
            colors.resize_with(mesh.parts.len(), Vec::new);
            let vertex_colors = if fullbright_parts
                .iter()
                .flatten()
                .any(|part| part.tint_scale.is_some())
            {
                lod.mesh.vertex_colors.into_boxed_slice()
            } else {
                Box::default()
            };
            lods.push(ColorLod {
                source: model,
                id: lod.id,
                key: lod.key,
                mesh,
                colors,
                fullbright_parts,
                vertex_colors,
                placement_diffuse,
                mirror_parts,
                vertical_billboard: None,
            });
        }) {
            last_error = Some(error);
        }
    }
    if lods.is_empty() {
        return Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no usable geometry")))
            .with_context(|| format!("cannot open {key}"));
    }
    lods.sort_by_key(|lod| lod.id);
    Ok((selected_model, name, lods))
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
        .get(&key)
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
            if object.speedtree.is_some() {
                continue;
            }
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
        assert_eq!((ready, unbaked), (4, 7));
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
