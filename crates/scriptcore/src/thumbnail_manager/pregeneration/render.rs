//! Produce an image for a single selected size. All input bytes come from
//! the player's mount or from the current session's thumbnail cache.
use std::{cell::OnceCell, io::Cursor};

use anyhow::{Context, Result};
use image::{imageops, ImageFormat, ImageReader, Limits, RgbaImage};
use oh_assets::compositor::Raster;
use oh_dbpf::Tgi;
use oh_formats::{catalog_wall, compound_blend, objd, sim_presets, texture, types};

use super::{catalog::COAT, Target};
use crate::resources::user_presets;
use crate::thumbnail_manager::{group_portrait, portraits, preparation::Scene};
use crate::{object_factory::saved_or_catalog, resources, thumbnail_frame::PortraitV1, windows};

fn pixels(bytes: &[u8]) -> Option<RgbaImage> {
    if bytes.starts_with(b"DDS ") {
        let texture = texture::parse(bytes).ok()?;
        let (w, h) = texture.mips().first()?.dimensions();
        if w.checked_mul(h)? > 64 * 1024 * 1024 {
            return None;
        }
        return RgbaImage::from_raw(w, h, texture.to_rgba8(0).ok()?);
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    Some(reader.decode().ok()?.into_rgba8())
}

fn encode(image: RgbaImage, [width, height]: [u32; 2]) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || image.is_empty() {
        return None;
    }
    let output = if image.dimensions() == (width, height) {
        image
    } else {
        imageops::resize(&image, width, height, imageops::FilterType::Triangle)
    };
    let mut bytes = Cursor::new(Vec::new());
    output.write_to(&mut bytes, ImageFormat::Png).ok()?;
    Some(bytes.into_inner())
}

fn authored_picture(target: Target) -> Option<Vec<u8>> {
    let data = saved_or_catalog(target.key).ok()??;
    let image = pixels(&data)?;
    if image.dimensions() == (target.extent[0], target.extent[1]) {
        return Some(data.into_owned());
    }
    encode(image, target.extent)
}

fn catalog_key(key: Tgi) -> Tgi {
    Tgi {
        group: key.group & 0xff00_0000,
        ..key
    }
}

fn texture_image(key: Tgi) -> Option<RgbaImage> {
    pixels(&saved_or_catalog(key).ok()??)
}

fn preset<'a>(
    key: Tgi,
    installed: &'a [objd::PresetXml],
    custom: &'a [user_presets::Preset],
) -> Result<Option<&'a [u16]>> {
    let id = key.group & 0x00ff_ffff;
    if id == 0 && installed.is_empty() {
        // A fixed-material model has no design to override its own textures.
        return Ok(None);
    }
    let item = if id == 0 {
        installed.first()
    } else {
        installed
            .iter()
            .find(|(number, _)| number & 0x00ff_ffff == id)
    };
    // Build products reserve the high preset bit for user designs. Objects
    // can also have an installed id in that range, which takes precedence.
    if id & 0x0080_0000 != 0 && (key.type_id != types::OBJD || item.is_none()) {
        let design = custom
            .iter()
            .find(|design| design.id == id)
            .context("unknown custom thumbnail preset")?;
        return Ok(Some(&design.xml));
    }
    let (_, xml) = item.context("unknown catalog thumbnail preset")?;
    Ok(Some(
        xml.as_deref()
            .context("unreadable catalog thumbnail preset")?,
    ))
}

fn design(key: Tgi, data: &[u8]) -> Result<Option<Raster>> {
    let installed = match key.type_id {
        types::OBJD => objd::object_presets_xml(data)?,
        catalog_wall::FINISH_TYPE => objd::finish_presets_xml(data)?,
        kind => objd::build::presets_xml(kind, data)?,
    };
    let custom = user_presets::for_product(catalog_key(key));
    preset(key, &installed, &custom)?
        .map(|xml| {
            crate::design::preset_raster(xml, None).context("cannot compose thumbnail material")
        })
        .transpose()
}

fn product(target: Target) -> Option<Scene> {
    product_scene(target.source, target.geometry, target.material, None)
}

/// A design-mode export already owns its live atlas. The catalog supplies
/// geometry and the camera, even before that design has a saved preset id.
pub(crate) fn design_scene(source: Tgi, raster: Raster) -> Option<Scene> {
    product_scene(source, 0, 0, Some(raster))
}

fn product_scene(
    source: Tgi,
    geometry: u32,
    material: u32,
    raster: Option<Raster>,
) -> Option<Scene> {
    use oh_formats::audio_tuning::name_hash;

    let surface = |data: &[u8]| match raster {
        Some(atlas) => Some(Some(atlas)),
        None => design(source, data).ok(),
    };
    let mut scene = Scene {
        geometry_id: if geometry != 0 {
            geometry
        } else {
            name_hash(match source.type_id {
                objd::build::FENCE => "thumbnailfence",
                types::STAIR_STYLE => "thumbnailstairs",
                _ => "thumbnail",
            })
        },
        material_id: material,
        ..Default::default()
    };
    let model = match source.type_id {
        types::MODL => source,
        types::OBJD => {
            let data = saved_or_catalog(catalog_key(source)).ok()??;
            scene.object_design = surface(&data)?;
            source
        }
        oh_formats::catalog_foundation::TYPE => {
            let data = saved_or_catalog(catalog_key(source)).ok()??;
            scene.object_design = surface(&data)?;
            objd::build::stilt_proxy(&data).ok()?
        }
        objd::build::FENCE | objd::build::FIREPLACE => {
            let data = saved_or_catalog(catalog_key(source)).ok()??;
            if source.type_id == objd::build::FENCE {
                let fence = objd::build::product(source.type_id, &data).ok()?.build?;
                scene.camera = Some(name_hash(if fence.half_wall {
                    "DefaultHalfWall"
                } else {
                    "DefaultFence"
                }));
                scene.object_design = surface(&data)?;
            }
            objd::build::preview_model(source.type_id, &data).ok()??
        }
        types::STAIR_STYLE | types::RAILING_STYLE => {
            let data = saved_or_catalog(catalog_key(source)).ok()??;
            let model = objd::parse_modular_models(source.type_id, &data).ok()?;
            scene.camera = Some(name_hash("DefaultStairs"));
            scene.object_design = surface(&data)?;
            model.tile?
        }
        catalog_wall::FINISH_TYPE => {
            let data = saved_or_catalog(catalog_key(source)).ok()??;
            let finish = objd::finish_product(&data).ok()?;
            scene.camera = Some(name_hash("DefaultPattern"));
            scene.object_design = surface(&data)?;
            finish.model_link.filter(|key| key.type_id == types::VPXY)?
        }
        _ => return None,
    };
    scene.object_model = Some(model);
    Some(scene)
}

fn sample(target: Target) -> Option<Vec<u8>> {
    use crate::windows::image_services::{build_cas_sample, render_sample};
    let source = target.source;
    let mut outfit = if source.type_id == COAT {
        let mut coat = sim_presets::parse_simo(&saved_or_catalog(source).ok()??).ok()?;
        coat.appearance.age = target.age_gender & 0x7f;
        coat.appearance.species = Some(target.age_gender & 0xcf00);
        coat
    } else {
        build_cas_sample(target.age_gender)?
    };
    let mut region = None;
    match source.type_id {
        types::SKIN_TONE_PRESET => {
            let preset = resources::skin::preset(resources::managed_key_bytes(Some(source)));
            let tone = resources::managed_key(preset[24..40].try_into().ok()?);
            let position = f32::from_le_bytes(preset[16..20].try_into().ok()?);
            if tone.type_id != types::TONE || !position.is_finite() {
                return None;
            }
            outfit.appearance.skin_tone = Some(tone);
            outfit.appearance.skin_tone_position = Some(position);
        }
        types::COMPOUND_BLEND => {
            let blend = compound_blend::parse(&saved_or_catalog(source).ok()??).ok()?;
            region = Some(blend.region);
            for entry in blend.entries {
                if !entry.amount.is_finite()
                    || entry.amount == 0.0
                    || entry.key.instance == crate::compound_blend::EXCLUDED_INSTANCE
                {
                    continue;
                }
                outfit
                    .face_blends
                    .retain(|item| item.key != Some(entry.key));
                outfit.face_blends.push(sim_presets::FaceBlend {
                    key: Some(entry.key),
                    weight: entry.amount,
                });
            }
        }
        types::FUR_BLEND => {
            outfit
                .face_blends
                .retain(|item| !item.key.is_some_and(|key| key.type_id == types::FUR_BLEND));
            outfit.face_blends.push(sim_presets::FaceBlend {
                key: Some(source),
                weight: 1.0,
            });
        }
        COAT => {}
        _ => return None,
    }
    render_sample(source, &outfit, region, target.extent)
}

pub(super) fn outfit(target: Target, scene: &Scene) -> Option<Vec<u8>> {
    if target.source.type_id == types::CASP {
        let Target { source, preset, .. } = target;
        let flags = target.age_gender;
        return windows::image_services::render_cas(source, preset, target.extent, flags, scene);
    }
    if let Some(model) = scene.models.first() {
        let frame = PortraitV1 {
            outfit: model.character.outfit_key.into(),
            age_gender: model.character.outfit.appearance.age_gender_species(),
            index: target.preset,
            camera: target.camera,
            technique: target.technique as u8,
            extent: target.extent,
            ..Default::default()
        };
        return portraits::render(frame, &model.outfit_bytes, scene);
    }
    if target.source.type_id != types::SIMO {
        return images()(target);
    }
    let bytes = resources::with_outfit(target.source, |data| Ok(data.to_vec())).ok()?;
    let frame = PortraitV1 {
        outfit: target.source.into(),
        age_gender: target.age_gender,
        index: target.preset,
        camera: target.camera,
        technique: target.technique as u8,
        extent: target.extent,
        ..Default::default()
    };
    portraits::render(frame, &bytes, scene)
}

/// One picture of a product outside the startup pass.
pub(crate) fn picture(target: Target) -> Option<Vec<u8>> {
    images()(target)
}

// Each job expands one source, geometry and material into several sizes.
// Keep its composed atlas alive only until the last size has been drawn.
pub(super) fn images() -> impl Fn(Target) -> Option<Vec<u8>> {
    let scene = OnceCell::new();
    move |target| image(target, &scene)
}

fn image(target: Target, scene: &OnceCell<Option<Scene>>) -> Option<Vec<u8>> {
    // Explicit custom artwork is a source asset. Generated images of other
    // types must be rebuilt, even when a previous size exists in the cache.
    if target.key.type_id & !3 == 0x2e75_c764 {
        return authored_picture(target);
    }
    let source = target.source;
    match source.type_id {
        types::COMPOUND_BLEND | types::SKIN_TONE_PRESET | types::FUR_BLEND | COAT => sample(target),
        objd::build::PAINT => {
            let data = saved_or_catalog(source).ok()??;
            let (texture, _) = catalog_wall::parse_terrain_brush(&data).ok()?;
            encode(texture_image(texture)?, target.extent)
        }
        _ => group_portrait::render(
            scene.get_or_init(|| product(target)).as_ref()?,
            target.extent,
            1,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn building_materials_select_design_ids_and_keep_the_product_group() {
        let installed = [(17, Some(vec![1, 2])), (5, Some(vec![3, 4])), (7, None)];
        let user = [user_presets::Preset {
            id: 0x0080_0011,
            xml: vec![5, 6],
            content_type: 0,
            subsort: 0,
        }];
        for type_id in [
            objd::build::FENCE,
            types::STAIR_STYLE,
            types::RAILING_STYLE,
            catalog_wall::FINISH_TYPE,
            types::OBJD,
        ] {
            let base = Tgi {
                type_id,
                group: 0x2800_0000,
                instance: 37,
            };
            let source = |id| Tgi {
                group: base.group | id,
                ..base
            };
            assert_eq!(catalog_key(source(user[0].id)), base);
            assert_eq!(preset(base, &[], &user).unwrap(), None);
            assert_eq!(preset(base, &installed, &user).unwrap(), Some(&[1, 2][..]));
            assert_eq!(
                preset(source(5), &installed, &user).unwrap(),
                Some(&[3, 4][..])
            );
            assert_eq!(
                preset(source(user[0].id), &installed, &user).unwrap(),
                Some(&[5, 6][..])
            );
            assert!(preset(source(7), &installed, &user).is_err());
            assert!(preset(source(8), &installed, &user).is_err());
        }
    }

    #[test]
    fn an_image_is_resized_to_the_requested_rectangle() {
        let source = RgbaImage::from_pixel(3, 2, image::Rgba([90, 20, 30, 255]));
        let png = encode(source, [1, 4]).unwrap();
        let image = pixels(&png).unwrap();
        assert_eq!(image.dimensions(), (1, 4));
        assert_eq!(image.get_pixel(0, 3).0, [90, 20, 30, 255]);
        assert!(pixels(&[0]).is_none());
    }
}
