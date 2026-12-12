//! Compiled CAS material nodes share the catalog string codec. Their image
//! references address the outer SIMO table, including null entries.

use std::collections::BTreeMap;

use oh_dbpf::Tgi;

use super::{ComplateString, Error, Reader};
use crate::character_materials::{Complate, Pattern};

pub(crate) fn parse_sim_material(
    data: &[u8],
    keys: &[Option<Tgi>],
) -> Result<Option<Complate>, Error> {
    let mut input = Reader(data);
    if input.word()? != 4 {
        return Err(Error::Invalid("CAS material version"));
    }
    if input.0.is_empty() {
        return Ok(None);
    }
    let (name, _, root) = node(&mut input, keys)?;
    let mut patterns = BTreeMap::new();
    for _ in 0..input.count()? {
        let (_, variable, pattern) = node(&mut input, keys)?;
        if input.word()? != 0 {
            return Err(Error::Invalid("nested CAS pattern"));
        }
        patterns.insert(variable, pattern);
    }
    if !input.0.is_empty() {
        return Err(Error::Invalid("CAS material length"));
    }
    Ok(Some(Complate {
        name,
        template: root.template,
        values: root.values,
        patterns,
    }))
}

fn node(input: &mut Reader<'_>, keys: &[Option<Tgi>]) -> Result<(String, String, Pattern), Error> {
    let template = key(input, keys)?;
    let name = text(input)?;
    let variable = text(input)?;
    let mut values = BTreeMap::new();
    for _ in 0..input.count()? {
        let property = text(input)?;
        let value = match input.byte()? {
            1 => text(input)?,
            2 => {
                let [b, g, r, a] = input.array()?;
                [r, g, b, a]
                    .map(|byte| (f32::from(byte) / 255.).to_string())
                    .join(",")
            }
            3 => key(input, keys)?
                .map(|key| format!("key:{key}"))
                .unwrap_or_default(),
            kind @ 4..=6 => {
                let mut numbers = Vec::with_capacity(usize::from(kind - 3));
                for _ in 3..kind {
                    let value = f32::from_le_bytes(input.array()?);
                    if !value.is_finite() {
                        return Err(Error::Invalid("CAS material scalar"));
                    }
                    numbers.push(value.to_string());
                }
                numbers.join(",")
            }
            7 => match input.byte()? {
                0 => "false".to_owned(),
                1 => "true".to_owned(),
                _ => return Err(Error::Invalid("CAS material flag")),
            },
            _ => return Err(Error::Invalid("CAS material property type")),
        };
        values.insert(property, value);
    }
    Ok((name, variable, Pattern { template, values }))
}

fn key(input: &mut Reader<'_>, keys: &[Option<Tgi>]) -> Result<Option<Tgi>, Error> {
    keys.get(usize::from(input.byte()?))
        .copied()
        .ok_or(Error::Invalid("CAS material key"))
}

fn text(input: &mut Reader<'_>) -> Result<String, Error> {
    let token = match input.complate_string()? {
        ComplateString::Inline(bytes) => {
            return std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| Error::Invalid("CAS material string"))
        }
        ComplateString::Token(token) => token,
    };
    // Expand only the property names consumed by the CAS and pattern readers.
    // Keep other tokens distinct without assigning them guessed meanings.
    Ok(match token {
        0 => "",
        0x05 => "daeFileName",
        0x07 => "Color",
        0x09 => "rgbmask",
        0x0b => "Background Image",
        0x0c => "HSVShift Bg",
        0x0d => "H Bg",
        0x0e => "V Bg",
        0x0f => "S Bg",
        0x10 => "Base H Bg",
        0x11 => "Base V Bg",
        0x12 => "Base S Bg",
        0x13 => "Mask",
        0x14 => "Multiplier",
        0x17 => "Specular",
        0x18 => "Overlay",
        0x20..=0x2f => {
            let channel = char::from(b'A' + token % 4);
            let suffix = ["", " Enabled", " Tiling", " Rotation"][usize::from((token - 0x20) / 4)];
            return Ok(format!("Stencil {channel}{suffix}"));
        }
        0x30..=0x3e => {
            let channel = char::from(b'A' + (token - 0x30) % 3);
            let suffix = ["", " Enabled", " Linked", " Rotation", " Tiling"]
                [usize::from((token - 0x30) / 3)];
            return Ok(format!("Pattern {channel}{suffix}"));
        }
        0x47..=0x4b => return Ok(format!("Color {}", token - 0x47)),
        0x4c..=0x4e => return Ok(format!("Channel {}", token - 0x4b)),
        0x4f => "Pattern D",
        0x50 => "Pattern D Tiling",
        0x51 => "Pattern D Enabled",
        0x52 => "Pattern D Linked",
        0x53 => "Pattern D Rotation",
        0x54..=0x56 => return Ok(format!("HSVShift {}", token - 0x53)),
        0x57..=0x59 => return Ok(format!("Channel {} Enabled", token - 0x56)),
        0x5a..=0x62 => {
            let component = ["H", "V", "S"][usize::from((token - 0x5a) % 3)];
            return Ok(format!("Base {component} {}", (token - 0x5a) / 3 + 1));
        }
        0x63..=0x6b => {
            let component =
                ["H", "S", "V", "H", "S", "V", "H", "V", "S"][usize::from(token - 0x63)];
            return Ok(format!("{component} {}", (token - 0x63) / 3 + 1));
        }
        _ => return Ok(format!("#{token:02X}")),
    }
    .to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: Tgi = Tgi {
        type_id: crate::types::DDS,
        group: 3,
        instance: 42,
    };

    #[test]
    fn ordered_keys_and_pattern_controls() -> Result<(), Error> {
        let mut data = 4u32.to_le_bytes().to_vec();
        data.push(0);
        data.extend(b"\x8aCasRgbMask\x80");
        data.extend(3u32.to_le_bytes());
        data.extend([0x13, 3, 1, 0x33, 7, 1, 0x3c, 5]);
        data.extend(2f32.to_le_bytes());
        data.extend(0.5f32.to_le_bytes());
        data.extend(1u32.to_le_bytes());
        data.extend([0, 0, 0x30]);
        data.extend(1u32.to_le_bytes());
        data.extend([0x40, 7, 2, 255, 0, 51, 255]);
        data.extend(0u32.to_le_bytes());
        let keys = [None, Some(IMAGE)];
        let material = parse_sim_material(&data, &keys)?.unwrap();
        assert_eq!(material.texture("Mask"), Some(IMAGE));
        let slot = material.clothing_patterns().unwrap()[0].unwrap();
        assert_eq!(slot.tiling, [2., 0.5]);
        assert_eq!(slot.pattern.values["Color 0"], "0.2,0,1,1");
        assert!(parse_sim_material(&data, &keys[..1]).is_err());
        for n in 0..data.len() {
            if n != 4 {
                assert!(parse_sim_material(&data[..n], &keys).is_err());
            }
        }
        assert!(parse_sim_material(&data[..4], &keys)?.is_none());
        data.push(0);
        assert!(parse_sim_material(&data, &keys).is_err());
        Ok(())
    }

    #[test]
    fn invalid_typed_properties_are_not_colors() {
        for (kind, bytes) in [(4, f32::NAN.to_le_bytes()), (7, [2, 0, 0, 0]), (8, [0; 4])] {
            let mut data = vec![4, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 7, kind];
            data.extend(bytes);
            data.extend(0u32.to_le_bytes());
            assert!(parse_sim_material(&data, &[None]).is_err());
        }
    }
}
