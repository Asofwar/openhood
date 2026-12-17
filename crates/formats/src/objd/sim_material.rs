//! Compiled CAS material nodes share the catalog string codec. Their image
//! references address the outer SIMO table, including null entries.

use std::collections::BTreeMap;

use oh_dbpf::Tgi;

use super::{ComplateString, Error, Reader};
use crate::character_materials::{Complate, Pattern};

mod xml;
pub use xml::design_presets_equal;
pub use xml::resource_key as material_key;
pub use xml::TattooPreset;
pub use xml::{encode_inline_design, remap_design_keys};
pub use xml::{material_value_words, material_xml, replace_material_colors};
pub use xml::{replace_preset_colors, replace_required_color};

struct Node {
    template: Option<Tgi>,
    name: String,
    variable: String,
    values: Vec<(String, Property)>,
    patterns: Vec<Node>,
}

enum Property {
    Text(String),
    Color([u8; 4]),
    Key(Option<Tgi>),
    Numbers(Vec<f32>),
    Flag(u8),
}

impl Property {
    // Preserve the renderer's full precision and absent texture semantics.
    fn render_text(self) -> Result<String, Error> {
        Ok(match self {
            Self::Text(text) => text,
            Self::Color([b, g, r, a]) => [r, g, b, a]
                .map(|byte| (f32::from(byte) / 255.).to_string())
                .join(","),
            Self::Key(key) => key.map(|key| format!("key:{key}")).unwrap_or_default(),
            Self::Numbers(numbers) => numbers
                .iter()
                .map(f32::to_string)
                .collect::<Vec<_>>()
                .join(","),
            Self::Flag(value @ 0..=1) => (value != 0).to_string(),
            Self::Flag(_) => return Err(Error::Invalid("CAS material flag")),
        })
    }
}

fn render_values(values: Vec<(String, Property)>) -> Result<BTreeMap<String, String>, Error> {
    values
        .into_iter()
        .map(|(name, value)| Ok((name, value.render_text()?)))
        .collect()
}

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
    let root = node(&mut input, keys, 0)?;
    if !input.0.is_empty() {
        return Err(Error::Invalid("CAS material length"));
    }
    let mut patterns = BTreeMap::new();
    for child in root.patterns {
        if !child.patterns.is_empty() {
            return Err(Error::Invalid("nested CAS pattern"));
        }
        patterns.insert(
            child.variable,
            Pattern {
                template: child.template,
                values: render_values(child.values)?,
            },
        );
    }
    Ok(Some(Complate {
        name: root.name,
        template: root.template,
        values: render_values(root.values)?,
        patterns,
    }))
}

pub(crate) fn compiled_preset_xml(
    data: &[u8],
    keys: &[Option<Tgi>],
) -> Result<Option<Vec<u16>>, Error> {
    // The script reader seeks past the format word, reads a single tree,
    // then resumes at the end of the block regardless of unused bytes.
    if data.len() <= 4 {
        return Ok(None);
    }
    let root = node(&mut Reader(&data[4..]), keys, 0)?;
    Ok(Some(xml::compiled(root)))
}

pub(super) fn object_xml(mut block: Reader<'_>, keys: &[Option<Tgi>]) -> Result<Vec<u16>, Error> {
    let root = node(&mut block, keys, 0)?;
    Ok(xml::compiled(root))
}

pub(super) fn text_inputs(data: &[u8]) -> Result<super::Material, Error> {
    let units = material_xml(data);
    let text = String::from_utf16(&units).map_err(|_| Error::Invalid("object material text"))?;
    xml::inputs(&text).ok_or(Error::Invalid("object material XML"))
}

fn node(input: &mut Reader<'_>, keys: &[Option<Tgi>], depth: usize) -> Result<Node, Error> {
    if depth >= 32 {
        return Err(Error::Invalid("CAS pattern depth"));
    }
    let template = key(input, keys)?;
    let name = text(input)?;
    let variable = text(input)?;
    let mut values = Vec::new();
    for _ in 0..input.count()? {
        let property = text(input)?;
        let value = match input.byte()? {
            1 => Property::Text(text(input)?),
            2 => Property::Color(input.array()?),
            3 => Property::Key(key(input, keys)?),
            kind @ 4..=6 => {
                let mut numbers = Vec::with_capacity(usize::from(kind - 3));
                for _ in 3..kind {
                    let value = f32::from_le_bytes(input.array()?);
                    if !value.is_finite() {
                        return Err(Error::Invalid("CAS material scalar"));
                    }
                    numbers.push(value);
                }
                Property::Numbers(numbers)
            }
            7 => Property::Flag(input.byte()?),
            _ => return Err(Error::Invalid("CAS material property type")),
        };
        values.push((property, value));
    }
    let mut patterns = Vec::new();
    for _ in 0..input.count()? {
        patterns.push(node(input, keys, depth + 1)?);
    }
    Ok(Node {
        template,
        name,
        variable,
        values,
        patterns,
    })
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
    // The two dictionaries use separate zero slots. The last short slot
    // also denotes an empty name.
    Ok(match token {
        0 | 0x3f | 0x40 => "",
        0x01 => "filename",
        0x02 => "X:",
        0x03 => "-1",
        0x04 => "assetRoot",
        0x05 => "daeFileName",
        0x06 => "daeFilePath",
        0x07 => "Color",
        0x08 => "ObjectRgbMask",
        0x09 => "rgbmask",
        0x0a => "specmap",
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
        0x15 => "Dirt Layer",
        0x16 => "1X Multiplier",
        0x17 => "Specular",
        0x18 => "Overlay",
        0x19 => "Face",
        0x1a => "partType",
        0x1b => "gender",
        0x1c => "bodyType",
        0x1d => "age",
        0x1e => "A",
        0x1f => "M",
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
        0x41 => "MaskWidth",
        0x42 => "MaskHeight",
        0x43 => "ObjectRgbaMask",
        0x44 => "RndColors",
        0x45 => "Flat Color",
        0x46 => "Alpha",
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
        0x6c => "true",
        0x6d => "1,0,0,0",
        0x6e => "defaultFlatColor",
        0x6f => "solidColor_1",
        _ => return Err(Error::Invalid("CAS material string token")),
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
    fn compiled_xml_preserves_typed_values_duplicates_and_nested_pattern_order() {
        let mut data = 4u32.to_le_bytes().to_vec();
        data.extend([0, 0x19, 0]);
        data.extend(7u32.to_le_bytes());
        data.extend([0x40, 0x01, 1, 0x81, b'1']);
        data.extend([0x13, 3, 1, 0x13, 3, 0]);
        data.extend([0x07, 2, 255, 0, 51, 128]);
        data.extend([0x33, 7, 1, 0x39, 4]);
        data.extend((-0.03125f32).to_le_bytes());
        data.extend([0x3c, 5]);
        data.extend(2.0f32.to_le_bytes());
        data.extend(0.5f32.to_le_bytes());
        data.extend(1u32.to_le_bytes());
        data.extend([1, 0x82, b'&', b'<', 0x30]);
        data.extend(0u32.to_le_bytes());
        data.extend(1u32.to_le_bytes());
        data.extend([0, 0, 0x40, 0x0f]);
        data.extend(0u32.to_le_bytes());
        data.extend(0u32.to_le_bytes());
        let keys = [None, Some(IMAGE)];
        let xml = compiled_preset_xml(&data, &keys).unwrap().unwrap();
        let expected = [
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            "<preset>",
            r#"  <complate name="Face" reskey="key:00000000:00000000:0000000000000000">"#,
            r#"    <value key="MaskWidth" value="1"/>"#,
            &format!(r#"    <value key="Mask" value="key:{IMAGE}"/>"#),
            r#"    <value key="Mask" value="key:00000000:00000000:0000000000000000"/>"#,
            r#"    <value key="Color" value="0.2000,0.0000,1.0000,0.5020"/>"#,
            r#"    <value key="Pattern A Enabled" value="true"/>"#,
            r#"    <value key="Pattern A Rotation" value="-0.0313"/>"#,
            r#"    <value key="Pattern A Tiling" value="2.0000,0.5000"/>"#,
            &format!(r#"    <pattern name="&amp;&lt;" reskey="key:{IMAGE}" variable="Pattern A">"#),
            r#"      <pattern name="" reskey="key:00000000:00000000:0000000000000000" variable="Pattern D"/>"#,
            "    </pattern>",
            "  </complate>",
            "</preset>",
        ].join("\r\n");
        assert_eq!(String::from_utf16(&xml).unwrap(), expected);
        for end in 5..data.len() {
            assert!(compiled_preset_xml(&data[..end], &keys).is_err());
        }
        assert!(parse_sim_material(&data, &keys).is_err());
    }

    #[test]
    fn script_material_skips_the_format_word_and_normalizes_nonzero_flags() {
        for n in 0..=4 {
            assert!(compiled_preset_xml(&[0; 4][..n], &[]).unwrap().is_none());
        }
        let mut data = vec![9, 0, 0, 0, 0, 0x19, 0, 1, 0, 0, 0, 0x33, 7, 2];
        data.extend(0u32.to_le_bytes());
        data.push(0xaa);
        let xml = compiled_preset_xml(&data, &[None]).unwrap().unwrap();
        assert!(String::from_utf16(&xml)
            .unwrap()
            .contains(r#"value="true""#));
        data[0] = 4;
        data.pop();
        assert!(parse_sim_material(&data, &[None]).is_err());
    }

    #[test]
    fn inline_lengths_and_dictionary_indices_use_the_full_prefix() {
        let mut data = vec![0xc1, 1];
        data.extend([b'x'; 257]);
        assert_eq!(text(&mut Reader(&data)).unwrap(), "x".repeat(257));
        assert_eq!(text(&mut Reader(&[0x3f])).unwrap(), "");
        assert_eq!(text(&mut Reader(&[0x40, 0x2f])).unwrap(), "solidColor_1");
        assert!(text(&mut Reader(&[0x40, 0x30])).is_err());
        assert!(text(&mut Reader(&[0x41, 0])).is_err());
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
