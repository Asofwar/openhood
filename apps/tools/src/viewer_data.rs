use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use oh_assets::catalog::{visit_model_lods, Catalog};
use oh_dbpf::Tgi;
use oh_formats::{rcol, types};
use oh_render::preview::{
    prepare_mesh, prepare_texture, PixelLayout, PreparedMesh, PreparedTexture,
};
use oh_vfs::Vfs;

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
        });
    }
    Ok(preview)
}

pub(crate) struct ColorLod {
    pub id: u32,
    pub key: Tgi,
    pub mesh: PreparedMesh,
    pub colors: Vec<Vec<Tgi>>,
}

pub(crate) fn load_geometry(
    vfs: &Vfs,
    catalog: &Catalog<'_>,
    key: Tgi,
) -> Result<(Tgi, String, Vec<ColorLod>)> {
    let (name, models, presets) = if key.type_id == types::OBJD {
        let (name, object) = catalog.describe(key)?;
        let models = catalog.model_keys(object.model_link.context("object has no model link")?);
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
        if let Err(error) = visit_model_lods(vfs, model, |lod| {
            if lod.is_shadow() || lod.mesh.indices.is_empty() || !seen_lods.insert(lod.key) {
                return;
            }
            let Ok(mesh) = prepare_mesh(&lod.mesh) else {
                return;
            };
            if lods.is_empty() {
                selected_model = model;
            }
            let mut colors: Vec<Vec<_>> = lod
                .mesh
                .parts
                .iter()
                .map(|part| {
                    part.textures
                        .iter()
                        .filter(|binding| binding.parameter == rcol::DIFFUSE_MAP)
                        .map(|binding| binding.texture)
                        .chain(presets.iter().copied())
                        .collect()
                })
                .collect();
            colors.resize_with(mesh.parts.len(), Vec::new);
            lods.push(ColorLod {
                id: lod.id,
                key: lod.key,
                mesh,
                colors,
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
        let entry = vfs.get(&key)?;
        let bytes = vfs.read(&entry).ok()?;
        let texture = decode_image(&bytes, options).ok()?;
        let index = preview.images.len();
        preview.images.push(texture);
        preview.texture_keys.push(key);
        Some(index)
    })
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
