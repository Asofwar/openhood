//! Prepare CAS colours for the character preview and saved lot actors.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use oh_assets::game_character::{self, EyeTint, GameCharacter, Hair, SkinLayer};
use oh_dbpf::Tgi;
use oh_formats::character_materials::{Complate, PatternColor, SkinRegion};
use oh_render::{
    character_material::{
        apply_animal_body, apply_eye_mask, apply_face_detail, apply_face_tint, apply_hair,
        apply_tattoo, paint_pelt, prepare_fabric, prepare_solid_eye, Fabric, FabricColor, Marking,
        PeltLayer, TattooLayer,
    },
    preview::{prepare_texture, PreparedTexture},
};
use oh_vfs::{Absent, Vfs};

/// Resolve the installed image inputs of a CAS preset into CPU-side colour maps.
pub struct CharacterPaint<'a>(pub &'a Vfs);

impl CharacterPaint<'_> {
    fn image(&self, key: Tgi) -> Result<PreparedTexture> {
        // The assets offer an image by the same rule, see `Vfs::find`.
        let resource = self
            .0
            .find(&key)
            .ok_or(Absent(key))
            .with_context(|| format!("missing DDS {key}"))?;
        prepare_texture(&self.0.read(&resource)?, false)
    }

    /// Compose the available coat masks in saved order.
    pub fn prepare_pelt(
        &self,
        game: &GameCharacter,
        warnings: &mut Vec<String>,
    ) -> Result<Option<PreparedTexture>> {
        let coat = game.pet_coat(self.0)?;
        if !coat.unavailable.is_empty() {
            warnings.push(format!(
                "{} coat layers unavailable",
                coat.unavailable.len()
            ));
        }
        if coat.layers.is_empty() {
            return Ok(None);
        }
        let keys = coat
            .layers
            .iter()
            .flat_map(|layer| {
                [
                    Some(layer.mask),
                    layer.marking.map(|marking| marking.border),
                ]
                .into_iter()
                .flatten()
            })
            .collect::<BTreeSet<_>>();
        let images = keys
            .into_iter()
            .map(|key| Ok((key, self.image(key)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let layers: Vec<_> = coat
            .layers
            .iter()
            .map(|layer| PeltLayer {
                mask: &images[&layer.mask],
                colors: layer.colors,
                opacity: layer.opacity,
                marking: layer.marking.map(|placement| Marking {
                    border: &images[&placement.border],
                    center: placement.center,
                    scale: placement.scale,
                    rotation: placement.rotation,
                }),
            })
            .collect();
        Ok(Some(paint_pelt(&layers)?))
    }

    /// Colour an animal body, tail or hair mesh.
    pub fn pet_surface(
        &self,
        game: &GameCharacter,
        part: Tgi,
        category: u32,
        coat: Option<&PreparedTexture>,
    ) -> Result<Option<PreparedTexture>> {
        let vfs = self.0;
        let read = |key| self.image(key);
        if matches!(category, 48..=50 | 55) {
            if let Some(hair) = game.animal_hair(vfs, part) {
                return Ok(Some(self.prepare_hair(&hair)?));
            }
        }
        if let Some(coat) = coat {
            if matches!(category, 47..=49) {
                if let Some(body) = game.animal_body(vfs, part)? {
                    let overlay = body.overlay.map(read).transpose()?;
                    let mut color =
                        apply_animal_body(coat, &read(body.multiplier)?, overlay.as_ref())?;
                    if category == 47 {
                        for eye in game.eye_paints(vfs)? {
                            if let EyeTint::Masked {
                                mask,
                                colors,
                                opacity,
                            } = eye.tint
                            {
                                apply_eye_mask(
                                    &mut color,
                                    &read(eye.overlay)?,
                                    &read(mask)?,
                                    colors,
                                    opacity,
                                )?;
                            }
                        }
                    }
                    return Ok(Some(color));
                }
            }
        }
        Ok(None)
    }

    /// Apply the layers of one skin atlas over the TONE detail: eyes, brows,
    /// facial hair and makeup, or tattoos and body hair.
    pub fn paint_skin(
        &self,
        game: &GameCharacter,
        region: SkinRegion,
        base: &mut PreparedTexture,
    ) -> Result<()> {
        let read = |key| self.image(key);
        for layer in game.skin_layers(self.0, region)? {
            match layer {
                SkinLayer::Hair(hair) => apply_face_detail(base, &self.prepare_hair(&hair)?)?,
                SkinLayer::Tint {
                    overlay,
                    color,
                    opacity,
                } => {
                    apply_face_tint(base, &read(overlay)?, color, opacity)?;
                }
                SkinLayer::Tattoo(paint) => {
                    let masks = paint
                        .pictures
                        .iter()
                        .map(|picture| read(picture.mask))
                        .collect::<Result<Vec<_>>>()?;
                    let layers: Vec<_> = paint
                        .pictures
                        .iter()
                        .zip(&masks)
                        .map(|(picture, mask)| TattooLayer {
                            mask,
                            colors: picture.colors,
                            area: picture.area,
                        })
                        .collect();
                    apply_tattoo(base, &layers, (paint.opacity, paint.area))?;
                }
                SkinLayer::Overlay(paint) => {
                    let overlay = read(paint.overlay)?;
                    match paint.tint {
                        EyeTint::Solid(color) => {
                            apply_face_detail(base, &prepare_solid_eye(&overlay, color)?)?;
                        }
                        EyeTint::Masked {
                            mask,
                            opacity,
                            colors,
                        } => {
                            apply_eye_mask(base, &overlay, &read(mask)?, colors, opacity)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Combine the authored masks, enabled pattern channels and stencils.
    pub fn clothing_fabric(&self, material: &Complate) -> Result<Option<PreparedTexture>> {
        let Some(clothing) = game_character::clothing(self.0, material)? else {
            return Ok(None);
        };
        let rgba = |key| self.image(key);
        let image_keys: BTreeSet<_> = clothing
            .fabrics
            .iter()
            .flatten()
            .flat_map(|fabric| {
                fabric
                    .paint
                    .mask
                    .into_iter()
                    .chain(
                        fabric
                            .paint
                            .layers
                            .iter()
                            .filter_map(|(_, paint)| match paint {
                                PatternColor::Hsv { image, .. } => Some(*image),
                                PatternColor::Solid(_) => None,
                            }),
                    )
            })
            .collect();
        let images = image_keys
            .into_iter()
            .map(|key| Ok((key, rgba(key)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let layers: [Vec<_>; 4] = std::array::from_fn(|index| {
            clothing.fabrics[index]
                .iter()
                .flat_map(|fabric| &fabric.paint.layers)
                .map(|&(channel, paint)| {
                    let paint = match paint {
                        PatternColor::Solid(rgb) => FabricColor::Solid(rgb),
                        PatternColor::Hsv { image, shift } => FabricColor::Hsv {
                            image: &images[&image],
                            shift,
                        },
                    };
                    (channel, paint)
                })
                .collect()
        });
        let fabrics = std::array::from_fn(|index| {
            clothing.fabrics[index].as_ref().map(|fabric| Fabric {
                base: fabric.paint.base,
                mask: fabric.paint.mask.map(|key| &images[&key]),
                layers: &layers[index],
                tiling: fabric.tiling,
            })
        });
        Ok(Some(prepare_fabric(
            &rgba(clothing.mask)?,
            &rgba(clothing.multiplier)?,
            clothing.overlay.map(rgba).transpose()?.as_ref(),
            &clothing
                .stencils
                .into_iter()
                .map(rgba)
                .collect::<Result<Vec<_>>>()?,
            fabrics,
        )?))
    }

    /// Apply the saved hair colours through the hair control image.
    pub fn prepare_hair(&self, hair: &Hair) -> Result<PreparedTexture> {
        apply_hair(
            &self.image(hair.diffuse)?,
            &self.image(hair.control)?,
            hair.colors,
        )
    }
}

#[cfg(test)]
mod tests {
    use oh_dbpf::PackageWriter;
    use oh_formats::types;
    use oh_vfs::Source;

    use super::*;

    #[test]
    fn an_image_of_the_first_expansion_is_found_under_its_paired_key() -> Result<()> {
        let mut words = [0u32; 32];
        words[1..5].copy_from_slice(&[124, 0x100f, 4, 4]);
        words[5] = 16;
        let format = [32, 0x41, 0, 32, 0xff, 0xff00, 0x00ff_0000, 0xff00_0000];
        words[19..27].copy_from_slice(&format);
        words[27] = 0x1000;
        words[0] = u32::from_le_bytes(*b"DDS ");
        let mut dds: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        dds.resize(128 + 4 * 4 * 4, 200);

        let key = |group| Tgi {
            type_id: types::DDS,
            group,
            instance: 7,
        };
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("ep1.package");
        let mut writer = PackageWriter::new();
        writer.add(key(0x0800_0000), &dds, false)?;
        std::fs::write(&path, writer.finish()?)?;
        let vfs = Vfs::new(vec![Source::new(path, 0)])?;
        // The preset of a part names the group without the expansion's bit.
        CharacterPaint(&vfs).prepare_hair(&Hair {
            diffuse: key(0),
            control: key(0),
            colors: [[0.5; 3]; 4],
        })?;
        Ok(())
    }
}
