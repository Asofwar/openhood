use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{
    casp,
    character_materials::{
        parse_complate, parse_pattern_paint, parse_tone, Complate, PatternColor, PatternPaint, Tone,
    },
    sim_presets, types,
};
use oh_vfs::{Absent, Vfs};

use crate::{
    animation::name_instance,
    cas_catalog,
    character::{CharacterSpec, PartSelection},
    character_assembly::CharacterScene,
    morphs::{self, Binding, BoneMorphs, DeformedCharacter},
};

mod eyes;
mod pelt;
mod stand_in;
pub use eyes::{EyePaint, EyeTint, SkinLayer, TattooPaint, TattooPicture};
pub use pelt::{AnimalBody, Hair, PetCoat};
pub use stand_in::replace_missing_parts;

const BODY_MORPHS: [(&str, casp::Role); 4] = [
    ("body_fat", casp::Role::Fat),
    ("body_fit", casp::Role::Fit),
    ("body_thin", casp::Role::Thin),
    ("body_special", casp::Role::Special),
];

/// Image and fabric inputs for a supported clothing color composition.
pub struct Clothing {
    pub mask: Tgi,
    pub multiplier: Tgi,
    pub overlay: Option<Tgi>,
    pub stencils: Vec<Tgi>,
    pub fabrics: [Option<ClothingFabric>; 4],
}

/// One resolved fabric behind an outer RGBA clothing mask.
pub struct ClothingFabric {
    pub paint: PatternPaint,
    pub tiling: [f32; 2],
}

fn is_image(vfs: &Vfs, key: Tgi) -> bool {
    key.type_id == types::DDS && vfs.find(&key).is_some()
}

/// The picture of an overlay or a stencil of clothing. The original passes over
/// a `DrawImage` step without its picture and draws the other steps, so the log
/// names the layer once and the clothing goes without it.
pub fn drawn_layer(vfs: &Vfs, key: Tgi) -> Option<Tgi> {
    let installed = is_image(vfs, key);
    if !installed {
        oh_vfs::log_once(format!(
            "clothing layer skipped: {key} is not an installed picture"
        ));
    }
    installed.then_some(key)
}

/// Resolves available color operations and image keys from installed clothing templates.
pub fn clothing(vfs: &Vfs, material: &Complate) -> Result<Option<Clothing>> {
    let Some(slots) = material.clothing_patterns() else {
        return Ok(None);
    };
    let (Some(mask), Some(multiplier)) = (material.texture("Mask"), material.texture("Multiplier"))
    else {
        return Ok(None);
    };
    let is_hat = material.name == "HairUniversal";
    let overlay = (!is_hat)
        .then(|| material.texture("Overlay"))
        .flatten()
        .and_then(|key| drawn_layer(vfs, key));
    let Some(stencils) = material.clothing_stencils() else {
        return Ok(None);
    };
    // HairUniversal draws hat stencils before the multiplier.
    if is_hat && !stencils.is_empty() {
        return Ok(None);
    }
    let stencils = stencils
        .into_iter()
        .filter_map(|key| drawn_layer(vfs, key))
        .collect();
    let image_available = |key: Tgi| is_image(vfs, key);
    if ![mask, multiplier].into_iter().all(image_available) {
        return Ok(None);
    }
    let rotation = material
        .values
        .get("Rotation")
        .map_or(Ok(0.0), |value| value.trim().parse::<f32>())
        .ok();
    let mut fabrics = [None, None, None, None];
    for (output, slot) in fabrics.iter_mut().zip(slots) {
        let Some(slot) = slot else {
            continue;
        };
        let Some(template) = slot.pattern.template.and_then(|key| vfs.find(&key)) else {
            return Ok(None);
        };
        let template = vfs.read(&template)?;
        let Some(paint) = parse_pattern_paint(&template, slot.pattern)? else {
            return Ok(None);
        };
        if paint
            .mask
            .is_some_and(|key| !image_available(key) || rotation != Some(0.))
            || paint.layers.iter().any(|&(_, color)| {
                matches!(color, PatternColor::Hsv { image, .. } if !image_available(image))
            })
        {
            return Ok(None);
        }
        *output = Some(ClothingFabric {
            paint,
            tiling: slot.tiling,
        });
    }
    Ok(Some(Clothing {
        mask,
        multiplier,
        overlay,
        stencils,
        fabrics,
    }))
}

/// An installed outfit with validated geometry selections and its original appearance.
pub struct GameCharacter {
    pub outfit_key: Tgi,
    pub outfit: sim_presets::Outfit,
    pub spec: CharacterSpec,
    /// CASP references resolved through the stock part family for geometry.
    pub geometry_aliases: BTreeMap<Tgi, Tgi>,
    pub materials: BTreeMap<Tgi, Vec<Complate>>,
    /// Embedded material records whose association to the geometry could not be confirmed.
    pub material_issues: Vec<Tgi>,
}

impl GameCharacter {
    /// Resolves the stock rig family from an outfit's age and species fields.
    pub fn rig_key(&self) -> Option<Tgi> {
        let appearance = &self.outfit.appearance;
        outfit_rig_key(appearance.species?, appearance.age)
    }

    /// Resolves the outfit's weighted bone adjustments through FACE and VPXY.
    pub fn bone_morphs(&self, vfs: &Vfs) -> BoneMorphs {
        morphs::outfit_bone_morphs(vfs, &self.outfit)
    }

    /// Reads the tone resource referenced by the outfit, when one is present.
    pub fn skin_tone(&self, vfs: &Vfs) -> Result<Option<Tone>> {
        self.outfit
            .appearance
            .skin_tone
            .map(|key| {
                let bytes = read(vfs, key)?;
                parse_tone(&bytes).with_context(|| format!("read tone {key}"))
            })
            .transpose()
    }

    /// Applies the outfit's stored body controls and facial blend links to its meshes.
    pub fn deform<'a>(
        &self,
        vfs: &Vfs,
        scene: &'a CharacterScene,
    ) -> Result<DeformedCharacter<'a>> {
        let mut spec = self.spec.clone();
        let mut bindings: BTreeMap<_, _> = BODY_MORPHS
            .into_iter()
            .map(|(name, role)| (name.to_owned(), Binding::PartRole(role)))
            .collect();
        if let Some(face) = scene
            .parts
            .iter()
            .find(|part| part.category == casp::Category(3))
        {
            for (i, source, weight) in morphs::face_weights(&self.outfit) {
                let name = format!("face_{i}");
                spec.morphs.insert(name.clone(), weight);
                bindings.insert(
                    name,
                    Binding::Resource {
                        part: face.key,
                        source,
                    },
                );
            }
        }
        morphs::deform(vfs, scene, &spec, &bindings)
    }
}

fn outfit_rig_key(species: u32, age: u32) -> Option<Tgi> {
    let name = match (species, age) {
        // Older outfits store the human species as 0x10000, version 21 as 0x100.
        (0x100 | 0x10000, 0x02) => "puRig",
        (0x100 | 0x10000, 0x04) => "cuRig",
        (0x100 | 0x10000, 0x08 | 0x10 | 0x20 | 0x40) => "auRig",
        // A small dog grows up from the same puppy as a large one.
        (0x200, 0x04) => "chRig",
        (0x300, 0x04) => "ccRig",
        (0x400 | 0x500, 0x04) => "cdRig",
        (0x200, 0x20 | 0x40) => "ahRig",
        (0x300, 0x20 | 0x40) => "acRig",
        (0x400, 0x20 | 0x40) => "adRig",
        (0x500, 0x20 | 0x40) => "alRig",
        _ => return None,
    };
    Some(Tgi {
        type_id: types::RIG,
        group: 0,
        instance: name_instance(name),
    })
}

/// Opens an explicit SIMO or the first Everyday outfit of a SIME.
pub fn load(vfs: &Vfs, preset: Tgi) -> Result<GameCharacter> {
    let outfit_key = match preset.type_id {
        types::SIME => {
            let bytes = read(vfs, preset)?;
            let categories = sim_presets::parse_sime_outfits(&bytes)
                .with_context(|| format!("read outfits for {preset}"))?;
            categories
                .iter()
                .find(|set| set.category == sim_presets::EVERYDAY_OUTFIT)
                .and_then(|set| set.outfits.first().copied())
                .with_context(|| format!("{preset} has no Everyday outfit"))?
        }
        types::SIMO => preset,
        _ => anyhow::bail!("{preset} is not a SIME or SIMO resource"),
    };
    let bytes = read(vfs, outfit_key)?;
    let outfit =
        sim_presets::parse_simo(&bytes).with_context(|| format!("read outfit {outfit_key}"))?;
    from_outfit(vfs, outfit_key, outfit)
}

/// Resolves an outfit read elsewhere, such as from a saved world, against the installed parts.
/// Parts that are not installed give way to the defaults of the game.
pub fn from_outfit(
    vfs: &Vfs,
    outfit_key: Tgi,
    mut outfit: sim_presets::Outfit,
) -> Result<GameCharacter> {
    replace_missing_parts(vfs, &mut outfit);
    let mut geometry_aliases = BTreeMap::new();
    let mut parts = Vec::new();
    let mut materials: BTreeMap<Tgi, Vec<Complate>> = BTreeMap::new();
    let mut material_issues = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, slot) in outfit.parts.iter().enumerate() {
        let Some(key) = slot.key else {
            continue;
        };
        ensure!(
            key.type_id == types::CASP,
            "outfit {outfit_key} lists {key} as a CASP"
        );
        let geometry = resolve_geometry_part(vfs, key);
        if geometry != key {
            geometry_aliases.insert(key, geometry);
        }
        if seen.insert(geometry) {
            parts.push(PartSelection {
                key: geometry,
                material_variant: None,
            });
        }
        let embedded = outfit.material(index);
        if slot.category == Some(23) {
            match eyes::resolve_preset(vfs, geometry, embedded) {
                Ok(Some(material)) => materials.entry(geometry).or_default().push(material),
                Ok(None) | Err(_) => material_issues.push(geometry),
            }
        } else if let Some(preset) = embedded {
            match preset {
                Ok(Some(material))
                    if matches_casp(vfs, geometry, &material)
                        || matches_material_inputs(vfs, geometry, &material) =>
                {
                    materials.entry(geometry).or_default().push(material);
                }
                // The coat resolver validates pet layer aliases and reports missing inputs.
                Ok(None) => {}
                Ok(Some(_)) | Err(_) if matches!(slot.category, Some(53 | 54)) => {}
                Ok(Some(_)) | Err(_) => material_issues.push(geometry),
            }
        }
    }
    let [fat, fit, thin] = outfit.appearance.body_weights.unwrap_or_default();
    let weights = [
        fat,
        fit,
        thin,
        outfit.appearance.morph_d.unwrap_or_default(),
    ];
    let morphs = BODY_MORPHS
        .into_iter()
        .zip(weights)
        .filter(|(_, weight)| *weight != 0.)
        .map(|((name, _), weight)| (name.to_owned(), weight))
        .collect();
    let spec = CharacterSpec::new(parts, morphs)?;
    Ok(GameCharacter {
        outfit_key,
        outfit,
        spec,
        geometry_aliases,
        materials,
        material_issues,
    })
}

fn matches_casp(vfs: &Vfs, part: Tgi, material: &Complate) -> bool {
    let Some(expected) = material.values.get("daeFileName") else {
        return false;
    };
    let Ok(bytes) = read(vfs, part) else {
        return false;
    };
    let Ok(part) = cas_catalog::load(vfs, part, &bytes) else {
        return false;
    };
    let name = part
        .name_utf16be
        .chunks_exact(2)
        .map(|unit| u16::from_be_bytes([unit[0], unit[1]]))
        .collect::<Vec<_>>();
    String::from_utf16(&name).is_ok_and(|name| name.eq_ignore_ascii_case(expected))
}

fn matches_material_inputs(vfs: &Vfs, key: Tgi, input: &Complate) -> bool {
    let anchors: &[&str] = match input.name.as_str() {
        "CasRgbMask" | "CasRgbaMask" | "Glasses" => &["Multiplier", "Mask"],
        "HairUniversal" => &["Diffuse Map", "Control Map"],
        "CasOverlayMultiTintable" => &["Face Overlay", "Mask"],
        "CasSkinOverlayTintable" => &["Face Overlay"],
        _ => return false,
    };
    let Ok(bytes) = read(vfs, key) else {
        return false;
    };
    let Ok(part) = cas_catalog::load(vfs, key, &bytes) else {
        return false;
    };
    part.presets.iter().any(|preset| {
        let Ok(Some(reference)) = parse_complate(preset.xml_utf16le) else {
            return false;
        };
        input.name == reference.name
            && input.template.is_some()
            && input.template == reference.template
            && anchors.iter().all(|name| {
                input.texture(name).is_some_and(|texture| {
                    texture.type_id == types::DDS
                        && texture.instance != 0
                        && reference.texture(name) == Some(texture)
                })
            })
    })
}

/// The installed resource of a part. The game's catalog compares only the top
/// byte of the group, so another low part names the same CASP.
fn resolve_geometry_part(vfs: &Vfs, key: Tgi) -> Tgi {
    let base = Tgi {
        group: key.group & 0xff00_0000,
        ..key
    };
    if vfs.find(&key).is_none() && vfs.find(&base).is_some() {
        base
    } else {
        key
    }
}

fn read(vfs: &Vfs, key: Tgi) -> Result<Cow<'_, [u8]>> {
    let entry = vfs.find(&key).ok_or(Absent(key))?;
    vfs.read(&entry).with_context(|| format!("read {key}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outfit_rig_keys_use_age_species_and_full_instance_hash() {
        let adult = outfit_rig_key(0x10000, 0x20).unwrap();
        assert_eq!(adult, "8EAF13DE:00000000:D057FCC534C1BCBB".parse().unwrap());
        assert_eq!(outfit_rig_key(0x100, 0x20), Some(adult));
        assert_eq!(outfit_rig_key(0x100, 0x40), Some(adult));
        assert_eq!(outfit_rig_key(0x100, 0x04), outfit_rig_key(0x10000, 0x04));
        assert_ne!(outfit_rig_key(0x10000, 0x04), Some(adult));
        assert_ne!(outfit_rig_key(0x400, 0x40), outfit_rig_key(0x500, 0x40));
        // Foals, kittens and puppies, with one puppy for both sizes of dog.
        let young = [0x200, 0x300, 0x400, 0x500].map(|species| outfit_rig_key(species, 0x04));
        assert_eq!(
            young.map(|rig| rig.map_or(0, |rig| rig.instance)),
            [
                885_827_812_177_490_598,
                16_211_884_107_451_928_547,
                11_781_438_286_623_925_594,
                11_781_438_286_623_925_594,
            ]
        );
        assert_eq!(outfit_rig_key(0, 0x20), None);
        assert_eq!(outfit_rig_key(0x200, 0x01), None);
    }

    #[test]
    fn clothing_goes_without_an_overlay_or_a_stencil_that_no_package_has() -> Result<()> {
        let image = |instance| Tgi {
            type_id: types::DDS,
            group: 0,
            instance,
        };
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("clothes.package");
        let mut writer = oh_dbpf::PackageWriter::new();
        for present in 1..=4 {
            writer.add(image(present), b"image", false)?;
        }
        std::fs::write(&path, writer.finish()?)?;
        let sources = vec![oh_vfs::Source::new(path, 0)];
        let vfs = Vfs::with_cache(sources, &folder.path().join("index"))?;
        let resolve = |mask, overlay, stencil| {
            let mut values = BTreeMap::from([
                ("Mask".to_owned(), format!("key:{}", image(mask))),
                ("Multiplier".to_owned(), format!("key:{}", image(2))),
                ("Overlay".to_owned(), format!("key:{}", image(overlay))),
                ("Stencil B".to_owned(), format!("key:{}", image(4))),
                ("Stencil A".to_owned(), format!("key:{}", image(stencil))),
            ]);
            for name in ["Stencil A Enabled", "Stencil B Enabled"] {
                values.insert(name.to_owned(), "true".to_owned());
            }
            let material = Complate {
                name: "CasRgbMask".into(),
                template: None,
                values,
                patterns: BTreeMap::new(),
            };
            clothing(&vfs, &material)
        };
        let whole = resolve(1, 3, 4)?.context("complete clothing")?;
        assert_eq!(whole.overlay, Some(image(3)));
        assert_eq!(whole.stencils, [image(4), image(4)]);
        let part = resolve(1, 8, 9)?.context("clothing without two layers")?;
        assert_eq!((part.mask, part.multiplier), (image(1), image(2)));
        assert_eq!(part.overlay, None);
        assert_eq!(part.stencils, [image(4)]);
        assert!(resolve(9, 3, 4)?.is_none());
        Ok(())
    }

    fn words(bytes: &mut Vec<u8>, values: &[u32]) {
        bytes.extend(values.iter().flat_map(|value| value.to_le_bytes()));
    }

    fn key(type_id: u32, instance: u64) -> Tgi {
        Tgi {
            type_id,
            group: 0,
            instance,
        }
    }

    #[test]
    fn bones_take_the_last_weight_of_a_key_with_its_sign() {
        let (face, bond) = (key(types::FACE, 1), key(types::BONE_DELTA, 2));
        // One region without a name and geometry, whose bones name the BOND.
        let mut blend = Vec::new();
        words(&mut blend, &[6]);
        blend.push(0);
        words(&mut blend, &[2, 1, 1, 0, 1, 0, 1f32.to_bits()]);
        words(&mut blend, &[bond.type_id, 0, 2, 0]);
        let mut delta = Vec::new();
        words(&mut delta, &[3, 1, 0, 0, 1]);
        words(&mut delta, &[2, 0, bond.type_id, 0, 44, 52]);
        words(&mut delta, &[1, 1, 42]);
        words(&mut delta, &[0; 10]);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("face.package");
        let mut package = oh_dbpf::PackageWriter::new();
        package.add(face, &blend, false).unwrap();
        package.add(bond, &delta, false).unwrap();
        std::fs::write(&path, package.finish().unwrap()).unwrap();
        let vfs = Vfs::with_cache(
            vec![oh_vfs::Source::new(path, 0)],
            &dir.path().join("index"),
        )
        .unwrap();

        let mut sim = stand_in::tests::outfit(0x1020, &[]);
        sim.face_blends = [0.5, -0.25]
            .map(|weight| sim_presets::FaceBlend {
                key: Some(face),
                weight,
            })
            .into();
        let bones = morphs::outfit_bone_morphs(&vfs, &sim);
        assert!(bones.issues.is_empty(), "{:?}", bones.issues);
        let weights: Vec<_> = bones.adjustments.iter().map(|row| row.weight).collect();
        assert_eq!(weights, [-0.25]);
        assert_eq!(morphs::face_weights(&sim), [(0, face, -0.25)]);
    }
}
