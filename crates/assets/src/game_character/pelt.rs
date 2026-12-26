use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::{
    casp,
    character_materials::{parse_complate, Complate, PeltPaint},
    types,
};
use oh_vfs::Vfs;

use crate::cas_catalog;

use super::{matches_casp, read, GameCharacter};

const COAT_LAYER: u32 = 53;
const BASE_COAT: u32 = 54;

/// Ordered, mounted coat layers for an installed pet outfit.
#[derive(Debug, Default)]
pub struct PetCoat {
    pub layers: Vec<PeltPaint>,
    pub unavailable: Vec<Tgi>,
}

/// The body surface inputs applied after coat paint.
#[derive(Debug)]
pub struct AnimalBody {
    pub overlay: Option<Tgi>,
    pub multiplier: Tgi,
}

/// The diffuse and control images for one hair color layer.
pub struct Hair {
    pub diffuse: Tgi,
    pub control: Tgi,
    /// Base, root, highlight and tip colors.
    pub colors: [[f32; 3]; 4],
}

impl GameCharacter {
    /// Resolves coat settings in compositing priority and SIMO order.
    pub fn pet_coat(&self, vfs: &Vfs) -> Result<PetCoat> {
        let mut layers = Vec::new();
        let mut unavailable = Vec::new();
        for (index, slot) in self.outfit.parts.iter().enumerate() {
            let (Some(key), Some(category @ (BASE_COAT | COAT_LAYER))) = (slot.key, slot.category)
            else {
                continue;
            };
            let key = self.geometry_aliases.get(&key).copied().unwrap_or(key);
            let bytes = read(vfs, key)?;
            let part = cas_catalog::load(vfs, key, &bytes)?;
            if part.category.0 != category {
                unavailable.push(key);
                continue;
            }
            let embedded = self.outfit.material(index).transpose()?.flatten();
            let default = default_preset(&part)?;
            let material = match embedded {
                Some(material) if matches_casp(vfs, key, &material) => Some(material),
                // Some stock base presets alias the CAS part name but keep its mask.
                Some(material)
                    if category == BASE_COAT
                        && default.as_ref().is_some_and(|base| {
                            base.name == "PeltRegion"
                                && material.name == base.name
                                && material.texture("Mask") == base.texture("Mask")
                        }) =>
                {
                    Some(material)
                }
                None => default,
                _ => None,
            };
            if let Some(paint) = material
                .as_ref()
                .and_then(Complate::pelt_paint)
                .filter(|paint| {
                    available(vfs, paint.mask)
                        && paint
                            .marking
                            .map_or(true, |marking| available(vfs, marking.border))
                })
            {
                layers.push((part.overlay_priority, paint));
            } else {
                unavailable.push(key);
            }
        }
        layers.sort_by_key(|(priority, _)| *priority);
        Ok(PetCoat {
            layers: layers.into_iter().map(|(_, paint)| paint).collect(),
            unavailable,
        })
    }

    /// Resolves the AnimalBody surface, including the CASP default for empty SIMO presets.
    pub fn animal_body(&self, vfs: &Vfs, key: Tgi) -> Result<Option<AnimalBody>> {
        let default;
        let material =
            if let Some(material) = self.materials.get(&key).and_then(|presets| presets.first()) {
                material
            } else {
                if self.material_issues.contains(&key) {
                    return Ok(None);
                }
                let bytes = read(vfs, key)?;
                default = default_preset(&cas_catalog::load(vfs, key, &bytes)?)?;
                let Some(material) = &default else {
                    return Ok(None);
                };
                material
            };
        if material.name != "AnimalBody" {
            return Ok(None);
        }
        let Some(multiplier) = material
            .texture("Multiplier")
            .filter(|&key| available(vfs, key))
        else {
            return Ok(None);
        };
        Ok(Some(AnimalBody {
            overlay: material
                .texture("Overlay")
                .filter(|&key| available(vfs, key)),
            multiplier,
        }))
    }

    /// Resolves the exposed AnimalHair color map inputs.
    pub fn animal_hair(&self, vfs: &Vfs, key: Tgi) -> Option<Hair> {
        let material = self.materials.get(&key)?.first()?;
        if material.name != "AnimalHair"
            || !material.values.get("IsHat")?.eq_ignore_ascii_case("false")
        {
            return None;
        }
        Hair::from_material(vfs, material, "Diffuse Map", "Control Map")
    }

    pub fn is_human_hair(&self, key: Tgi) -> bool {
        self.human_hair_material(key).is_some()
    }

    fn human_hair_material(&self, key: Tgi) -> Option<&Complate> {
        let material = self.materials.get(&key)?.first()?;
        (material.name == "HairUniversal").then_some(material)
    }

    pub fn human_hair(&self, vfs: &Vfs, key: Tgi) -> Option<Hair> {
        let material = self.human_hair_material(key)?;
        Hair::from_material(vfs, material, "Diffuse Map", "Control Map")
    }

    pub fn scalp_hair<'a>(&'a self, vfs: &'a Vfs) -> impl Iterator<Item = Hair> + 'a {
        self.materials
            .values()
            .flatten()
            .filter_map(move |material| {
                Hair::overlay(
                    vfs,
                    material,
                    "DrawsOnScalp",
                    "Scalp Diffuse Map",
                    "Scalp Control Map",
                )
            })
    }
}

impl Hair {
    pub(super) fn face_overlay(vfs: &Vfs, material: &Complate) -> Option<Self> {
        Self::overlay(
            vfs,
            material,
            "DrawsOnFace",
            "Face Diffuse Map",
            "Face Control Map",
        )
    }

    fn overlay(
        vfs: &Vfs,
        material: &Complate,
        enabled: &str,
        diffuse: &str,
        control: &str,
    ) -> Option<Self> {
        if material.name != "HairUniversal"
            || !material.values.get(enabled)?.eq_ignore_ascii_case("true")
        {
            return None;
        }
        Self::from_material(vfs, material, diffuse, control)
    }

    fn from_material(vfs: &Vfs, material: &Complate, diffuse: &str, control: &str) -> Option<Self> {
        let diffuse = material
            .texture(diffuse)
            .filter(|&key| available(vfs, key))?;
        let control = material
            .texture(control)
            .filter(|&key| available(vfs, key))?;
        let mut colors = [[0.; 3]; 4];
        for (color, name) in colors.iter_mut().zip([
            "Diffuse Color",
            "Root Color",
            "Highlight Color",
            "Tip Color",
        ]) {
            *color = material.color(name)?;
        }
        Some(Self {
            diffuse,
            control,
            colors,
        })
    }
}

fn default_preset(part: &casp::CasPart<'_>) -> Result<Option<Complate>> {
    Ok(part
        .presets
        .first()
        .map(|p| parse_complate(p.xml_utf16le))
        .transpose()?
        .flatten())
}

fn available(vfs: &Vfs, key: Tgi) -> bool {
    key.type_id == types::DDS && vfs.find(&key).is_some()
}
