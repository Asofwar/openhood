//! The managed export argument is a typed property stream. Keep the
//! name, title and description as Unicode until writing the XML manifest.
use crate::download_content::source::Reader;
use oh_formats::property_stream::Properties;
use std::fmt::Write;

#[derive(Default)]
pub(super) struct Meta {
    pub title: String,
    pub description: String,
    pub tags: String,
    pub subtype: u32,
}

pub(super) fn escape(text: &str) -> String {
    let normalized = text
        .chars()
        .filter(|c| {
            matches!(*c, '\t' | '\n' | '\r')
                || (*c >= ' ' && !matches!(*c, '\u{fffe}' | '\u{ffff}'))
        })
        .collect::<String>();
    quick_xml::escape::escape(normalized.as_str()).into_owned()
}

fn text(p: &Properties<'_>, id: u32) -> Option<String> {
    let bytes = p.value(id ^ 0x1519_6597).ok()?;
    Some(String::from_utf16_lossy(&Reader(bytes).text()?))
}
fn word(p: &Properties<'_>, tag: u32) -> Option<u32> {
    Some(u32::from_le_bytes(*p.value(tag).ok()?.first_chunk()?))
}
fn decimal(p: &Properties<'_>, id: u32) -> Option<u32> {
    word(p, id ^ 0xf128_8606)
}

fn node(out: &mut String, key: &str, value: impl std::fmt::Display) {
    let _ = write!(out, "<{key}>{value}</{key}>");
}

impl Meta {
    pub(super) fn read(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() {
            return Some(Self::default());
        }
        let p = Properties::read(bytes).ok()?;
        let title = text(&p, 0xda56_c66d).unwrap_or_default();
        let description = text(&p, 0x7256_9652).unwrap_or_default();
        let mut out = String::new();
        for (tag, name) in [
            (0xda56_c66d, "name"),
            (0x7256_9652, "description"),
            (0x2699_c285, "bio"),
            (0x06e7_7736, "lotName"),
            (0x06e7_783e, "householdName"),
            (0x36c2_6d31, "patternType"),
            (0x2a98_ce9b, "matCategory"),
        ] {
            if let Some(s) = text(&p, tag) {
                node(&mut out, name, escape(&s));
            }
        }
        for (tag, name) in [
            (0xfcb2_9f51, "lottype"),
            (0x8cfd_50ab, "minlevel"),
            (0xa6df_077d, "maxlevel"),
            (0x9a2a_a7e0, "familyfunds"),
            (0x0e9a_241d, "numMembers"),
            (0x158b_4b7b, "numLotThumbs"),
        ] {
            if let Some(n) = word(&p, tag ^ 0x0415_642b) {
                node(&mut out, name, n as i32);
            }
        }
        for (tag, name) in [
            (0x058d_3e61, "dimX"),
            (0x058d_3e63, "dimZ"),
            (0x0860_928e, "lotResSubType"),
            (0x0860_92a9, "lotComSubType"),
            (0x06c0_e361, "numLots"),
            (0x06d7_a8fc, "numResidentialLots"),
            (0x06d7_a908, "numCommercialLots"),
            (0x06d7_a91a, "numOccupiedLots"),
            (0x06d7_a93a, "numSims"),
            (0x6e1f_a105, "age"),
            (0x62fd_a92b, "gender"),
            (0x920d_9b86, "species"),
        ] {
            if let Some(n) = decimal(&p, tag) {
                node(&mut out, name, n);
            }
        }
        for (tag, name) in [
            (0xc956_c73b, "bodypart"),
            (0x76fb_1577, "outfittype"),
            (0x8088_68a3, "agegenderflags"),
            (0x22a5_c041, "objecttype"),
            (0xbdc1_d699, "roomcategory"),
            (0x4601_761c, "buildcategory"),
            (0x93c9_c5ac, "buycategory"),
            (0x92dc_b215, "presetsubsort"),
        ] {
            if let Some(n) = decimal(&p, tag) {
                node(&mut out, name, format_args!("0x{n:08x}"));
            }
        }
        for (tag, name) in [
            (0xdaf2_1eb2u32, "buysubcategory"),
            (0x0cb7_7fcc, "buysubcategory2"),
            (0x071e_8aed, "buyroomsubcategory"),
        ] {
            if let Ok(bytes) = p.value(tag ^ 0xee28_814f) {
                let n = u64::from_le_bytes(*bytes.first_chunk()?);
                node(&mut out, name, format_args!("0x{n:016x}"));
            }
        }
        for (tag, name) in [
            (0xbc59_1cf3, "price"),
            (0x18f4_362c, "fitness"),
            (0xbc4c_9e84, "weight"),
            (0x4290_0505, "skintoneindex"),
        ] {
            if let Some(bits) = word(&p, tag ^ 0x4edc_d7a9) {
                let n = f32::from_bits(bits);
                if !n.is_finite() {
                    return None;
                }
                node(&mut out, name, format_args!("{n:.6}"));
            }
        }
        for (tag, name) in [
            (0xe089_5f19u32, "moodleticonflag"),
            (0x74b2_c7ff, "moodleticondegree"),
        ] {
            if let Ok(bytes) = p.value(tag ^ 0xf328_896c) {
                let n = u16::from_le_bytes(*bytes.first_chunk()?);
                node(&mut out, name, format_args!("0x{n:08x}"));
            }
        }
        if let Some(n) =
            word(&p, 0x158b_4b7b ^ 0x0415_642b).filter(|&n| n > 0 && n <= p.len() as u32)
        {
            let base = b"lotthumb".iter().fold(0x811c9dc5u32, |h, c| {
                h.wrapping_mul(0x01000193) ^ u32::from(*c)
            });
            out.push_str("<lotThumbs>");
            for i in 0..n {
                let key = base.wrapping_add(i) ^ 0xfff7_5a95;
                if let Ok(child) = p.value(key).and_then(Properties::read) {
                    if let Some(name) = text(&child, 0x758b_6c61) {
                        node(&mut out, "lotThumb", escape(&name));
                    }
                }
            }
            out.push_str("</lotThumbs>");
        }
        Some(Self {
            title,
            description,
            tags: out,
            subtype: decimal(&p, 0xc956_c73b).unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binary_name_and_negative_level_are_serialized_as_xml_values() {
        let mut data = vec![1, 0, 0, 0, 0, 0];
        let name = "A&B Ж";
        let units = name.encode_utf16().collect::<Vec<_>>();
        data.extend((units.len() as u32).to_le_bytes());
        data.extend(units.into_iter().flat_map(u16::to_le_bytes));
        let level = data.len() as u32;
        data.extend((-2i32).to_le_bytes());
        let end = data.len() as u32;
        data[2..6].copy_from_slice(&end.to_le_bytes());
        data.extend(2u16.to_le_bytes());
        for value in [
            0xda56_c66du32 ^ 0x1519_6597,
            6,
            0x8cfd_50ab ^ 0x0415_642b,
            level,
        ] {
            data.extend(value.to_le_bytes());
        }
        let m = Meta::read(&data).unwrap();
        assert_eq!(m.title, name);
        assert_eq!(m.tags, "<name>A&amp;B Ж</name><minlevel>-2</minlevel>");
    }
}
