//! Convert resolved material attributes into a sparse compositor operation.

use super::hash;
use oh_dbpf::Tgi;
use oh_formats::character_materials::{PropertyReference, Step, StepParameter};
use std::collections::BTreeMap;

const DRAW_IMAGE: u32 = 0xa152_00b1;
const REMAPPED_CHANNEL_SELECT: u32 = 0x8908_05db;
const SKIN_TONE: u32 = 0x43b5_54e3;
const HSV_SHIFT: u32 = 0xdc09_84b9;
const SET_TARGET: u32 = 0xd6bd_8695;
const CAS_PICK_DATA: u32 = 0xc6b6_ac1f;
const COLOR_FILL: u32 = 0x9cd1_269d;
const CHANNEL_SELECT: u32 = 0x1e36_3b9b;
const DRAW_FABRIC: u32 = 0x0342_10a5;
const HAIR_TONE: u32 = 0x5d7c_85d4;

pub(super) fn operation(name: &str) -> Option<u32> {
    Some(match hash(name) {
        0x164a_5d56 => DRAW_IMAGE,
        0x35e1_a160 => REMAPPED_CHANNEL_SELECT,
        0xc687_d59a => SKIN_TONE,
        0xb67c_2ef8 => HSV_SHIFT,
        0x9f5e_1918 => SET_TARGET,
        0xc6b6_ac1f => CAS_PICK_DATA,
        0xd6ff_5131 => COLOR_FILL,
        0xd0e6_9002 => CHANNEL_SELECT,
        0xdb41_02ec => DRAW_FABRIC,
        0xe86b_3f31 => HAIR_TONE,
        _ => return None,
    })
}

pub(super) fn build(
    attributes: &[(String, String)],
    patterns: &BTreeMap<u32, Tgi>,
) -> Option<Step> {
    let mut id = 0;
    let mut values = BTreeMap::new();
    for (name, value) in attributes {
        let key = hash(name);
        if key == hash("type") {
            id = operation(value)?;
        } else {
            values.insert(key, value.as_str());
        }
    }
    let mut fields = Fields {
        values,
        step: Step {
            id: Some(id),
            parameters: Vec::new(),
            references: Vec::new(),
        },
    };
    match id {
        0 => return Some(fields.step),
        SET_TARGET => {
            if fields.text("renderTarget") == "RenderTarget_B" {
                fields.set(hash("renderTarget"), 7, 0x021e_9cd4u32.to_le_bytes());
            }
            return Some(fields.step);
        }
        _ => fields.destination(),
    }
    if matches!(
        id,
        DRAW_IMAGE | DRAW_FABRIC | CHANNEL_SELECT | REMAPPED_CHANNEL_SELECT | HSV_SHIFT
    ) {
        fields.source();
    }
    if matches!(
        id,
        DRAW_IMAGE | CAS_PICK_DATA | CHANNEL_SELECT | REMAPPED_CHANNEL_SELECT | HSV_SHIFT
    ) {
        fields.texture();
    }
    match id {
        DRAW_FABRIC => {
            let key = *patterns.get(&hash(fields.text("pattern")))?;
            fields.reference(0xdcff_6d7b, Some(key));
        }
        CHANNEL_SELECT | REMAPPED_CHANNEL_SELECT => {
            fields.vector("select", hash("ChannelSelect"), [1., 0., 0., 0.]);
            if id == REMAPPED_CHANNEL_SELECT {
                const REMAP_FLAG: u32 = 0xd49e_8879;
                fields.set(REMAP_FLAG, 0, [u8::from(fields.boolean(REMAP_FLAG, false))]);
            }
        }
        HSV_SHIFT => fields.vector("hsvShift", hash("hsvShift"), [0.; 4]),
        COLOR_FILL => {
            let packed = color(fields.text("color"));
            if packed != 0 {
                fields.set(hash("color"), 7, packed.to_le_bytes());
            }
        }
        _ => {}
    }
    fields.step.parameters.sort_unstable_by_key(|p| p.property);
    Some(fields.step)
}

struct Fields<'a> {
    values: BTreeMap<u32, &'a str>,
    step: Step,
}

impl Fields<'_> {
    fn text(&self, name: &str) -> &str {
        self.values.get(&hash(name)).copied().unwrap_or_default()
    }

    fn boolean(&self, key: u32, default: bool) -> bool {
        self.values
            .get(&key)
            .map_or(default, |v| v.eq_ignore_ascii_case("true"))
    }

    fn set(&mut self, property: u32, encoding: u8, value: impl Into<Vec<u8>>) {
        self.step.parameters.push(StepParameter {
            property,
            encoding,
            value: value.into(),
        });
    }

    fn reference(&mut self, property: u32, key: Option<Tgi>) {
        self.step.references.push(PropertyReference {
            property,
            key: key.filter(|k| k.type_id != 0),
        });
    }

    fn vector(&mut self, name: &str, property: u32, default: [f32; 4]) {
        if let Some(value) = components(self.text(name), Some(default[3])) {
            if value != default {
                self.set(
                    property,
                    11,
                    value
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect::<Vec<_>>(),
                );
            }
        }
    }

    fn rectangle(&mut self, name: &str) {
        if let Some(rect) = components(self.text(name), None) {
            if rect != [0., 0., 1., 1.] {
                self.set(
                    hash(name),
                    10,
                    rect.into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect::<Vec<_>>(),
                );
            }
        }
    }

    fn destination(&mut self) {
        let bias = self.scalar("maskBias");
        if bias != 0. {
            self.set(hash("maskBias"), 9, bias.to_le_bytes());
            self.vector("maskSelect", hash("maskSelect"), [0.; 4]);
            self.reference(
                0x49de_3b16,
                resource(self.text("mask"), self.text("maskGroup")),
            );
        }
        self.rectangle("destRect");
        let write: u32 = match self.text("colorWrite") {
            "Red" => 1,
            "Green" => 2,
            "Blue" => 4,
            "Alpha" => 8,
            "Color" => 7,
            _ => 15,
        };
        self.set(hash("colorWrite"), 3, write.to_le_bytes());
        if self.boolean(hash("enableBlending"), false) {
            self.set(hash("enableBlending"), 0, [1]);
            const BLENDS: [&str; 13] = [
                "Zero",
                "One",
                "SrcColor",
                "InvSrcColor",
                "SrcAlpha",
                "InvSrcAlpha",
                "DestAlpha",
                "InvDestAlpha",
                "DestColor",
                "InvDestColor",
                "SrcAlphaSat",
                "BlendFactor",
                "InvBlendFactor",
            ];
            for name in ["srcBlend", "dstBlend"] {
                let blend = self.text(name);
                if let Some(value) = BLENDS.iter().position(|&v| v == blend).filter(|&v| v != 0) {
                    self.set(hash(name), 3, (value as u32).to_le_bytes());
                }
            }
        }
    }

    fn scalar(&self, name: &str) -> f32 {
        number(self.text(name)).map_or(0., |(value, _)| value)
    }

    fn source(&mut self) {
        let rotation = self.scalar("rotation");
        self.set(hash("rotation"), 9, rotation.to_le_bytes());
        if !self.boolean(hash("enableFiltering"), true) {
            self.set(hash("enableFiltering"), 0, [0]);
        }
        self.rectangle("sourceRect");
    }

    fn texture(&mut self) {
        let source = match self.text("texture") {
            "RenderTexture_A" => Some(0x021e_9cd3u32),
            "RenderTexture_B" => Some(0x021e_9cd5),
            _ => None,
        };
        if let Some(value) = source {
            self.set(0x8a70_06db, 7, value.to_le_bytes());
        } else {
            self.reference(
                0xf6cc_8471,
                resource(self.text("texture"), self.text("textureGroup")),
            );
        }
        let clamp = hash("clampTexture");
        self.set(clamp, 0, [u8::from(self.boolean(clamp, false))]);
    }
}

// The scalar conversion accepts a decimal prefix, including an optional exponent.
fn number(text: &str) -> Option<(f32, &str)> {
    let text = text.trim_start();
    let mut tail = text
        .strip_prefix(['+', '-'])
        .unwrap_or(text)
        .trim_start_matches(|c: char| c.is_ascii_digit());
    if let Some(fraction) = tail.strip_prefix('.') {
        tail = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    if let Some(exp) = tail.strip_prefix(['e', 'E']) {
        let exp = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        let rest = exp.trim_start_matches(|c: char| c.is_ascii_digit());
        if exp.len() != rest.len() {
            tail = rest;
        }
    }
    Some((text[..text.len() - tail.len()].parse().ok()?, tail))
}

// A fourth component is mandatory for a rectangle. Three components suffice
// for a vector or a color and leave its fourth component at the given default.
fn components(text: &str, fourth: Option<f32>) -> Option<[f32; 4]> {
    let (x, tail) = number(text)?;
    let (y, tail) = number(tail.strip_prefix(',')?)?;
    let (z, tail) = number(tail.strip_prefix(',')?)?;
    let w = tail
        .strip_prefix(',')
        .and_then(number)
        .map(|(w, _)| w)
        .or(fourth)?;
    Some([x, y, z, w])
}

fn color(text: &str) -> u32 {
    let Some([r, g, b, a]) = components(text, Some(1.)) else {
        return 0;
    };
    // At this magnitude the f32 spacing is one. Retain the rounded low bits
    // without saturating a component before packing it into the color.
    let channel = |c: f32| (c * 255. + 12_582_912.).to_bits().wrapping_sub(0x4b40_0000);
    (channel(a) << 24) | (channel(r) << 16) | (channel(g) << 8) | channel(b)
}

fn resource(text: &str, group: &str) -> Option<Tgi> {
    if let Some((_, leaf)) = text.rsplit_once('\\') {
        let stem = leaf.split('.').next().filter(|name| !name.is_empty())?;
        let group = group.trim_start();
        let digits = group.strip_prefix(['+', '-']).unwrap_or(group);
        let magnitude = digits
            .bytes()
            .take_while(u8::is_ascii_digit)
            .fold(0u64, |n, digit| {
                n.saturating_mul(10).saturating_add(u64::from(digit - b'0'))
            });
        let group = if group.starts_with('-') {
            magnitude.wrapping_neg()
        } else {
            magnitude
        };
        return Some(Tgi {
            type_id: oh_formats::types::DDS,
            group: group as u32,
            instance: crate::clip_ids::name_hash(stem.as_bytes()),
        });
    }
    // Preset keys use variable-width hexadecimal components.
    fn hex(text: &str) -> &str {
        let text = text.trim_start();
        text.strip_prefix("0x")
            .or_else(|| text.strip_prefix("0X"))
            .unwrap_or(text)
    }
    let (kind, rest) = text.strip_prefix("key:")?.split_once(':')?;
    let (group, instance) = rest.split_once(':')?;
    let instance = hex(instance)
        .split(|c: char| !c.is_ascii_hexdigit())
        .next()?;
    Some(Tgi {
        type_id: u32::from_str_radix(hex(kind), 16).ok()?,
        group: u32::from_str_radix(hex(group), 16).ok()?,
        instance: u64::from_str_radix(instance, 16).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(attrs: &[(&str, &str)]) -> Step {
        let attrs = attrs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<Vec<_>>();
        build(&attrs, &BTreeMap::new()).unwrap()
    }

    fn params(step: &Step) -> Vec<(u32, u8, &[u8])> {
        step.parameters
            .iter()
            .map(|p| (p.property, p.encoding, p.value.as_slice()))
            .collect()
    }

    fn floats(values: [f32; 4]) -> Vec<u8> {
        values.into_iter().flat_map(f32::to_le_bytes).collect()
    }

    #[test]
    fn distinguishes_absent_unknown_and_named_operations() {
        let empty = step(&[("other", "value")]);
        assert_eq!(empty.id, Some(0));
        assert!(empty.parameters.is_empty() && empty.references.is_empty());
        for value in ["", "unknown"] {
            assert!(build(&[("type".into(), value.into())], &BTreeMap::new()).is_none());
        }
        for (name, id) in [("SkinTone", 0x43b5_54e3), ("HairTone", 0x5d7c_85d4)] {
            let s = step(&[("TYPE", name), ("texture", "key:1:2:3"), ("rotation", "90")]);
            assert_eq!(s.id, Some(id));
            assert!(s.references.is_empty());
            assert_eq!(
                params(&s),
                [(0xb07b_3b93, 3, 15u32.to_le_bytes().as_slice())]
            );
        }
    }

    #[test]
    fn image_has_sparse_defaults_and_keeps_unresolved_key() {
        let s = step(&[
            ("type", "drawIMAGE"),
            ("destRect", "0,0,1,1"),
            ("sourceRect", "1,2,3"),
            ("srcBlend", "One"),
            ("maskBias", "-0"),
            ("mask", "key:1:2:3"),
            ("maskSelect", "1,0,0,0"),
            ("texture", "key:0:1:2"),
        ]);
        assert_eq!(s.id, Some(0xa152_00b1));
        assert_eq!(
            params(&s),
            [
                (0x49f9_96db, 9, 0f32.to_le_bytes().as_slice()),
                (0x655f_d973, 0, &[0]),
                (0xb07b_3b93, 3, &15u32.to_le_bytes()),
            ]
        );
        assert_eq!(s.references.len(), 1);
        assert_eq!(s.references[0].property, 0xf6cc_8471);
        assert_eq!(s.references[0].key, None);
    }

    #[test]
    fn path_groups_keep_low_bits_and_keys_preserve_explicit_groups() {
        for (input, group) in [
            ("4294967295", u32::MAX),
            ("4294967304more", 8),
            ("-2", u32::MAX - 1),
        ] {
            assert_eq!(resource(r"dir\sample.dds", input).unwrap().group, group);
        }
        assert_eq!(resource("key:1:0xff:3", "4").unwrap().group, 255);
        for input in ["", "sample.dds", "key:1:2", r"dir\.dds"] {
            assert!(resource(input, "4").is_none());
        }
    }

    #[test]
    fn pick_data_uses_mask_and_texture_without_source_geometry() {
        let s = step(&[
            ("type", "CASPickData"),
            ("texture", r"dir\Sample.v1.dds"),
            ("textureGroup", "-1"),
            ("maskBias", "-0.25"),
            ("maskSelect", "0,1,0"),
            ("mask", "key:0x3:04:123456789a"),
            ("clampTexture", "True"),
            ("rotation", "90"),
            ("sourceRect", "1,1,2,2"),
            ("enableFiltering", "false"),
            ("colorWrite", "Alpha"),
        ]);
        assert_eq!(s.id, Some(0xc6b6_ac1f));
        assert_eq!(
            params(&s),
            [
                (0x1f09_1259, 11, floats([0., 1., 0., 0.]).as_slice()),
                (0x3a32_60e6, 9, &(-0.25f32).to_le_bytes()),
                (0x655f_d973, 0, &[1]),
                (0xb07b_3b93, 3, &8u32.to_le_bytes()),
            ]
        );
        assert_eq!(s.references.len(), 2);
        assert_eq!(s.references[0].property, 0x49de_3b16);
        assert_eq!(
            s.references[0].key,
            Some(Tgi {
                type_id: 3,
                group: 4,
                instance: 0x12_3456_789a
            })
        );
        assert_eq!(s.references[1].property, 0xf6cc_8471);
        assert_eq!(
            s.references[1].key,
            Some(Tgi {
                type_id: oh_formats::types::DDS,
                group: u32::MAX,
                instance: crate::clip_ids::name_hash(b"sample"),
            })
        );
    }

    #[test]
    fn fabric_requires_catalog_entry_and_carries_source_and_blending() {
        let attrs = [
            ("type", "DrawFabric"),
            ("pattern", "DOTS"),
            ("texture", "RenderTexture_B"),
            ("sourceRect", "-1, 0, 2, 3"),
            ("destRect", "0,0,2,2"),
            ("rotation", "1e1"),
            ("enableFiltering", ""),
            ("enableBlending", "TRUE"),
            ("srcBlend", "Zero"),
            ("dstBlend", "InvSrcAlpha"),
            ("colorWrite", "Color"),
        ]
        .map(|(k, v)| (k.into(), v.into()));
        let key = Tgi {
            type_id: 1,
            group: 2,
            instance: 3,
        };
        assert!(build(&attrs, &BTreeMap::new()).is_none());
        let s = build(&attrs, &BTreeMap::from([(hash("dots"), key)])).unwrap();
        assert_eq!(s.id, Some(0x0342_10a5));
        assert_eq!(s.references.len(), 1);
        assert_eq!(s.references[0].property, 0xdcff_6d7b);
        assert_eq!(s.references[0].key, Some(key));
        assert_eq!(
            params(&s),
            [
                (0x048f_7567, 3, 5u32.to_le_bytes().as_slice()),
                (0x49f9_96db, 9, &10f32.to_le_bytes()),
                (0xa3aa_fc98, 10, &floats([-1., 0., 2., 3.])),
                (0xb07b_3b93, 3, &7u32.to_le_bytes()),
                (0xe1d6_d01f, 10, &floats([0., 0., 2., 2.])),
                (0xe27f_e962, 0, &[0]),
                (0xfbf3_10c7, 0, &[1]),
            ]
        );
    }

    #[test]
    fn target_and_texture_enums_are_distinct() {
        let a = step(&[
            ("type", "SetTarget"),
            ("renderTarget", "RenderTarget_A"),
            ("maskBias", "1"),
        ]);
        assert_eq!(a.id, Some(0xd6bd_8695));
        assert!(a.parameters.is_empty() && a.references.is_empty());
        let b = step(&[("type", "SetTarget"), ("renderTarget", "RenderTarget_B")]);
        assert_eq!(
            params(&b),
            [(0xa2c9_1332, 7, 0x021e_9cd4u32.to_le_bytes().as_slice())]
        );
        for (texture, source) in [
            ("RenderTexture_A", 0x021e_9cd3u32),
            ("RenderTexture_B", 0x021e_9cd5),
        ] {
            let s = step(&[
                ("type", "HSVShift"),
                ("texture", texture),
                ("hsvShift", "-1,0,0.5,1"),
            ]);
            assert_eq!(s.id, Some(0xdc09_84b9));
            assert!(s.references.is_empty());
            assert!(params(&s).contains(&(0x8a70_06db, 7, &source.to_le_bytes())));
            assert!(params(&s).contains(&(0xb67c_2ef8, 11, &floats([-1., 0., 0.5, 1.]))));
        }
    }

    #[test]
    fn channel_selection_has_red_default_and_remapping_flag() {
        let s = step(&[("type", "ChannelSelect"), ("select", "1,0,0,0")]);
        assert_eq!(s.id, Some(0x1e36_3b9b));
        assert_eq!(s.parameters.len(), 3);
        let s = step(&[("type", "RemappedChannelSelect"), ("select", "0,0,1,0")]);
        assert_eq!(s.id, Some(0x8908_05db));
        assert!(params(&s).contains(&(0xd0e6_9002, 11, &floats([0., 0., 1., 0.]))));
        assert!(params(&s).contains(&(0xd49e_8879, 0, &[0])));
    }

    #[test]
    fn color_fill_rounds_channels_and_omits_zero() {
        for (color, packed) in [("1,0.5,0", 0xffff_8000u32), ("0,0,1,0.5", 0x8000_00ff)] {
            let s = step(&[("type", "ColorFill"), ("color", color)]);
            assert_eq!(s.id, Some(0x9cd1_269d));
            assert!(params(&s).contains(&(0xb017_48da, 7, &packed.to_le_bytes())));
        }
        for color in ["0,0,0,0", "1,1", ""] {
            assert_eq!(
                step(&[("type", "ColorFill"), ("color", color)])
                    .parameters
                    .len(),
                1
            );
        }
    }
}
