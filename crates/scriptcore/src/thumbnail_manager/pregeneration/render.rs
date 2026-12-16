//! Produce an image for a single selected size. All input bytes come from
//! the player's mount or from the current session's thumbnail cache.
use std::io::Cursor;

use image::{imageops, ImageFormat, ImageReader, Limits, RgbaImage};
use oh_dbpf::Tgi;
use oh_formats::{catalog_wall, compound_blend, objd, sim_presets, texture, types};

use super::{catalog::COAT, Target};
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

pub(super) fn archived(target: Target) -> Option<Vec<u8>> {
    let data = windows::packed_image(target.key)?;
    let image = pixels(&data)?;
    if image.dimensions() == (target.extent[0], target.extent[1]) {
        return Some(data);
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

fn finish(key: Tgi) -> Option<RgbaImage> {
    let id = key.group & 0x00ff_ffff;
    let base = catalog_key(key);
    let custom = resources::user_presets::for_product(base);
    let values = if let Some(design) = custom.iter().find(|design| design.id == id) {
        design.xml.clone()
    } else {
        let list = objd::finish_presets_xml(&saved_or_catalog(base).ok()??).ok()?;
        list.into_iter()
            .find(|(preset, _)| id == 0 || *preset == id)?
            .1?
    };
    let xml: Vec<_> = values.into_iter().flat_map(u16::to_le_bytes).collect();
    let material = objd::design_inputs(&xml).ok()?;
    material.diffuse.into_iter().find_map(texture_image)
}

fn product(source: Tgi) -> Option<Tgi> {
    match source.type_id {
        types::OBJD | types::MODL => Some(source),
        objd::build::FENCE | objd::build::FIREPLACE => {
            let data = saved_or_catalog(catalog_key(source)).ok()??;
            objd::build::preview_model(source.type_id, &data).ok()?
        }
        types::STAIR_STYLE | types::RAILING_STYLE => {
            let data = saved_or_catalog(catalog_key(source)).ok()??;
            let model = objd::parse_modular_models(source.type_id, &data).ok()?;
            model.tile.or(model.step).or(model.trim)
        }
        _ => None,
    }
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
    render_sample(source, &outfit, target.extent)
}

pub(super) fn outfit(target: Target, scene: &Scene) -> Option<Vec<u8>> {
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
        return image(target);
    }
    let draw = || {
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
    };
    draw()
}

pub(super) fn image(target: Target) -> Option<Vec<u8>> {
    let source = target.source;
    match source.type_id {
        types::CASP => windows::image_services::render_cas(
            source,
            target.preset,
            target.extent,
            target.age_gender,
        ),
        types::COMPOUND_BLEND | types::SKIN_TONE_PRESET | types::FUR_BLEND | COAT => sample(target),
        catalog_wall::FINISH_TYPE => encode(finish(source)?, target.extent),
        objd::build::PAINT => {
            let data = saved_or_catalog(source).ok()??;
            let (texture, _) = catalog_wall::parse_terrain_brush(&data).ok()?;
            encode(texture_image(texture)?, target.extent)
        }
        _ => {
            let scene = Scene {
                object_model: Some(product(source)?),
                geometry_id: target.geometry,
                material_id: target.material,
                ..Default::default()
            };
            group_portrait::render(&scene, target.extent, 1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
