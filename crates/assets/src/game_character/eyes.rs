use std::collections::BTreeSet;

use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{parse_complate, parse_pattern_paint, Complate, Error, SkinRegion},
    types,
};
use oh_vfs::Vfs;

use crate::cas_catalog;

use super::{matches_casp, read, GameCharacter, Hair};

/// The atlas detail image and original tint inputs for one eye overlay.
pub struct EyePaint {
    pub overlay: Tgi,
    pub tint: EyeTint,
}

/// Face overlay tint modes used by installed eye parts.
pub enum EyeTint {
    Solid([f32; 3]),
    Masked {
        mask: Tgi,
        opacity: f32,
        colors: [Option<[f32; 3]>; 4],
    },
}

/// One picture of a tattoo and the corners it is stretched over.
pub struct TattooPicture {
    pub mask: Tgi,
    pub colors: [[f32; 3]; 4],
    pub area: [f32; 4],
}

/// The pictures of a tattoo in drawing order. The opacity counts inside of
/// `area` only.
pub struct TattooPaint {
    pub pictures: Vec<TattooPicture>,
    pub opacity: f32,
    pub area: [f32; 4],
}

pub enum SkinLayer {
    Hair(Hair),
    Overlay(EyePaint),
    Tint {
        overlay: Tgi,
        color: [f32; 3],
        opacity: f32,
    },
    Tattoo(TattooPaint),
}

impl GameCharacter {
    /// Resolves the eye overlay recipes in outfit order.
    pub fn eye_paints(&self, vfs: &Vfs) -> Result<Vec<EyePaint>> {
        let mut paints = Vec::new();
        let mut seen = BTreeSet::new();
        for slot in self
            .outfit
            .parts
            .iter()
            .filter(|slot| slot.category == Some(23))
        {
            let Some(key) = slot.key else { continue };
            let key = self.geometry_aliases.get(&key).copied().unwrap_or(key);
            if !seen.insert(key) {
                continue;
            }
            for material in self.materials.get(&key).into_iter().flatten() {
                if let Some(paint) = eye_paint(vfs, material)? {
                    paints.push(paint);
                }
            }
        }
        Ok(paints)
    }

    /// Resolves the layers of one skin atlas in CASP overlay priority and
    /// outfit order.
    pub fn skin_layers(&self, vfs: &Vfs, region: SkinRegion) -> Result<Vec<SkinLayer>> {
        let mut layers = Vec::new();
        let mut seen = BTreeSet::new();
        for slot in &self.outfit.parts {
            let Some(key) = slot.key else { continue };
            let key = self.geometry_aliases.get(&key).copied().unwrap_or(key);
            if !seen.insert(key) {
                continue;
            }
            for material in self.materials.get(&key).into_iter().flatten() {
                if atlas(material) != region {
                    continue;
                }
                let layer = match material.name.as_str() {
                    "HairUniversal" => Hair::face_overlay(vfs, material).map(SkinLayer::Hair),
                    "CasSkinOverlayTintable" => skin_tint(vfs, material),
                    "CasSkinOverlayColorizable" | "CasOverlayMultiTintable" => {
                        eye_paint(vfs, material)?.map(SkinLayer::Overlay)
                    }
                    "Tattoo" => tattoo(vfs, material).map(SkinLayer::Tattoo),
                    _ => None,
                };
                if let Some(layer) = layer {
                    let bytes = read(vfs, key)?;
                    let priority = cas_catalog::load(vfs, key, &bytes)?.overlay_priority;
                    layers.push((priority, layer));
                }
            }
        }
        layers.sort_by_key(|(priority, _)| *priority);
        Ok(layers.into_iter().map(|(_, layer)| layer).collect())
    }
}

/// The atlas that a template paints. The body wears the tattoos and most of
/// the body hair.
fn atlas(material: &Complate) -> SkinRegion {
    match material.values.get("partType").map(|part| part.trim()) {
        Some(part) if part.eq_ignore_ascii_case("Body") => SkinRegion::Body,
        Some(part) if part.eq_ignore_ascii_case("Scalp") => SkinRegion::Scalp,
        _ => SkinRegion::Face,
    }
}

fn numbers<const N: usize>(material: &Complate, name: &str) -> Option<[f32; N]> {
    let mut values = material.values.get(name)?.split(',');
    let mut numbers = [0.; N];
    for number in &mut numbers {
        *number = values.next()?.trim().parse().ok()?;
    }
    values.next().is_none().then_some(numbers)
}

fn tattoo(vfs: &Vfs, material: &Complate) -> Option<TattooPaint> {
    let area = |layer: &str| {
        let [left, top] = numbers(material, &format!("{layer}UpperLeft"))?;
        let [right, bottom] = numbers(material, &format!("{layer}LowerRight"))?;
        Some([left, top, right, bottom])
    };
    let mut pictures = Vec::new();
    for layer in (1..=5).map(|number| format!("Layer{number}")) {
        let enabled = material.values.get(&format!("{layer}Enabled"));
        if !enabled.is_some_and(|flag| flag.trim().eq_ignore_ascii_case("true")) {
            continue;
        }
        let mut colors = [[0.; 3]; 4];
        for (color, channel) in colors.iter_mut().zip(['R', 'G', 'B', 'A']) {
            *color = material.color(&format!("{layer}Color{channel}"))?;
        }
        let name = format!("{layer}Mask");
        let Some(mask) = image(vfs, material, &name) else {
            oh_vfs::log_once(format!(
                "tattoo layer skipped: {name} {:?} is not an installed picture",
                material.texture(&name)
            ));
            continue;
        };
        pictures.push(TattooPicture {
            mask,
            colors,
            area: area(&layer)?,
        });
    }
    let [_, _, _, opacity] = numbers(material, "ColorAlphaMultiply")?;
    Some(TattooPaint {
        pictures,
        opacity,
        area: area("")?,
    })
}

fn skin_tint(vfs: &Vfs, material: &Complate) -> Option<SkinLayer> {
    Some(SkinLayer::Tint {
        overlay: image(vfs, material, "Face Overlay")?,
        color: material.color("Tint Color")?,
        opacity: opacity(material)?,
    })
}

fn image(vfs: &Vfs, material: &Complate, name: &str) -> Option<Tgi> {
    material
        .texture(name)
        .filter(|key| key.type_id == types::DDS && vfs.find(key).is_some())
}

fn opacity(material: &Complate) -> Option<f32> {
    material
        .values
        .get("Opacity")
        .map_or(Some(1.), |value| value.trim().parse().ok())
        .filter(|value| (0. ..=1.).contains(value))
}

pub(super) fn resolve_preset(
    vfs: &Vfs,
    key: Tgi,
    embedded: Option<Result<Option<Complate>, Error>>,
) -> Result<Option<Complate>> {
    let embedded = embedded.transpose()?.flatten();
    if embedded
        .as_ref()
        .is_some_and(|material| matches_casp(vfs, key, material))
    {
        return Ok(embedded);
    }
    let bytes = read(vfs, key)?;
    let cas = cas_catalog::load(vfs, key, &bytes)?;
    if cas.category.0 != 23 {
        return Ok(None);
    }
    let Some(default) = cas.presets.first() else {
        return Ok(None);
    };
    let default = parse_complate(default.xml_utf16le)?;
    Ok(match embedded {
        None => default,
        Some(material)
            if default.as_ref().is_some_and(|base| {
                base.name == "CasOverlayMultiTintable"
                    && material.name == base.name
                    && material.texture("Face Overlay") == base.texture("Face Overlay")
                    && material.texture("Mask") == base.texture("Mask")
            }) =>
        {
            Some(material)
        }
        _ => None,
    })
}

fn eye_paint(vfs: &Vfs, material: &Complate) -> Result<Option<EyePaint>> {
    let texture = |name| image(vfs, material, name);
    let Some(overlay) = texture("Face Overlay") else {
        return Ok(None);
    };
    let tint = match material.name.as_str() {
        "CasSkinOverlayColorizable" => {
            let Some(pattern) = material.patterns.get("Pattern A") else {
                return Ok(None);
            };
            let Some(template) = pattern.template.and_then(|key| vfs.find(&key)) else {
                return Ok(None);
            };
            let Some(paint) = parse_pattern_paint(&vfs.read(&template)?, pattern)?
                .filter(|paint| paint.mask.is_none())
            else {
                return Ok(None);
            };
            EyeTint::Solid(paint.base)
        }
        "CasOverlayMultiTintable" => {
            let Some(mask) = texture("Mask") else {
                return Ok(None);
            };
            let Some(opacity) = opacity(material) else {
                return Ok(None);
            };
            let mut colors = [None; 4];
            for (color, channel) in colors.iter_mut().zip(['A', 'B', 'C', 'D']) {
                let name = format!("Tint Color {channel}");
                match material
                    .values
                    .get(&format!("{name} Enabled"))
                    .map(|flag| flag.trim())
                {
                    Some(flag) if flag.eq_ignore_ascii_case("true") => {
                        let Some(rgb) = material.color(&name) else {
                            return Ok(None);
                        };
                        *color = Some(rgb);
                    }
                    Some(flag) if flag.eq_ignore_ascii_case("false") => {}
                    _ => return Ok(None),
                }
            }
            EyeTint::Masked {
                mask,
                opacity,
                colors,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(EyePaint { overlay, tint }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;
    use oh_vfs::Source;

    fn material(part: &str) -> Complate {
        template(&format!(r#"<value key="partType" value="{part}"/>"#))
    }

    fn template(values: &str) -> Complate {
        let xml = format!(
            r#"<preset><complate name="Tattoo" reskey="key:0333406C:00000000:0000000000000001">{values}</complate></preset>"#
        );
        let bytes: Vec<u8> = xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
        parse_complate(&bytes).unwrap().unwrap()
    }

    #[test]
    fn the_template_names_the_atlas_that_it_paints() {
        assert_eq!(atlas(&material("Body")), SkinRegion::Body);
        assert_eq!(atlas(&material("Face")), SkinRegion::Face);
        assert_eq!(atlas(&material("Scalp")), SkinRegion::Scalp);
    }

    #[test]
    fn a_tattoo_layer_without_its_mask_leaves_the_other_layers() {
        let mask = |instance| Tgi {
            type_id: types::DDS,
            group: 0,
            instance,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tattoo.package");
        let mut package = PackageWriter::new();
        for present in [1, 3] {
            package.add(mask(present), b"image", false).unwrap();
        }
        std::fs::write(&path, package.finish().unwrap()).unwrap();
        let vfs = Vfs::with_cache(vec![Source::new(path, 0)], &dir.path().join("index")).unwrap();
        let layer = |number: u64| {
            let colors: String = ['R', 'G', 'B', 'A']
                .map(|channel| {
                    format!(r#"<value key="Layer{number}Color{channel}" value="1,0,0,1"/>"#)
                })
                .concat();
            format!(
                r#"<value key="Layer{number}Enabled" value="true"/><value key="Layer{number}Mask" value="key:{}"/><value key="Layer{number}UpperLeft" value="0,0"/><value key="Layer{number}LowerRight" value="1,1"/>{colors}"#,
                mask(number)
            )
        };
        let whole = r#"<value key="ColorAlphaMultiply" value="1,1,1,1"/><value key="UpperLeft" value="0,0"/><value key="LowerRight" value="1,1"/>"#;
        let masks = |numbers: &[u64]| {
            let layers: String = numbers.iter().map(|&number| layer(number)).collect();
            let paint = tattoo(&vfs, &template(&format!("{layers}{whole}"))).unwrap();
            let pictures = paint.pictures.iter();
            pictures.map(|picture| picture.mask).collect::<Vec<_>>()
        };
        assert_eq!(masks(&[1, 3]), [mask(1), mask(3)]);
        assert_eq!(masks(&[1, 2, 3]), [mask(1), mask(3)]);
    }
}
