use std::collections::BTreeSet;

use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::{
    casp,
    character_materials::{parse_complate, parse_pattern_paint, Complate, Error},
    types,
};
use oh_vfs::Vfs;

use super::{matches_casp, read, GameCharacter};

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
    let cas = casp::parse(&bytes)?;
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
    let texture = |name| {
        material
            .texture(name)
            .filter(|key| key.type_id == types::DDS && vfs.get(key).is_some())
    };
    let Some(overlay) = texture("Face Overlay") else {
        return Ok(None);
    };
    let tint = match material.name.as_str() {
        "CasSkinOverlayColorizable" => {
            let Some(pattern) = material.patterns.get("Pattern A") else {
                return Ok(None);
            };
            let Some(template) = pattern.template.and_then(|key| vfs.get(&key)) else {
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
            let opacity = material
                .values
                .get("Opacity")
                .and_then(|value| value.trim().parse::<f32>().ok())
                .filter(|value| (0. ..=1.).contains(value));
            let Some(opacity) = opacity else {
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
