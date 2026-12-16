//! The tattoo operations address root properties, one-based layer numbers
//! and up to four color channels. They share the design preset codec.
use super::{format_numbers, read_with_names, rgba, serialize, value_id, Material, Names, Value};

const CHANNELS: [char; 4] = ['R', 'G', 'B', 'A'];
const OPACITY: &str = "ColorAlphaMultiply";

/// A parsed design or the uncooked text retained when XML decoding failed.
pub struct TattooPreset {
    data: Result<Material, Vec<u16>>,
    names: Names,
}

impl TattooPreset {
    pub fn read(units: Vec<u16>) -> Self {
        let mut names = Names::default();
        let data = String::from_utf16(&units)
            .ok()
            .and_then(|text| read_with_names(&text, &mut names))
            .ok_or(units);
        Self { data, names }
    }

    pub fn into_units(self) -> Vec<u16> {
        match self.data {
            Ok(material) => serialize(material),
            Err(original) => original,
        }
    }

    fn first(&self, name: &str) -> Option<(usize, &Value)> {
        self.data
            .as_ref()
            .ok()?
            .values
            .iter()
            .enumerate()
            .filter(|(_, value)| value.name == name)
            .min_by_key(|(_, value)| value.order)
    }

    fn word(&self, name: &str) -> Option<u32> {
        self.first(name)?.1.word()
    }

    fn flag(&self, name: &str) -> Option<bool> {
        self.first(name)?.1.bytes.first().map(|&v| v != 0)
    }

    fn replace(&mut self, name: &str, kind: u32, bytes: Vec<u8>, text: String) {
        let Some((index, _)) = self.first(name) else {
            return;
        };
        let Ok(root) = &mut self.data else { return };
        root.values.remove(index);
        let order = value_id(self.names.intern(name), kind, &bytes);
        if !root.values.iter().any(|v| v.order == order) {
            root.values.push(Value {
                kind,
                name: name.to_owned(),
                order,
                text,
                bytes,
            });
        }
    }

    fn color(&mut self, name: &str, color: u32) {
        let bytes = color.to_le_bytes();
        self.replace(name, 2, bytes.to_vec(), format_numbers(&rgba(bytes)));
    }

    fn mask(&self, layer: i32) -> Option<&Value> {
        let value = self.first(&format!("Layer{layer}Mask"))?.1;
        (value.bytes.len() == 16).then_some(value)
    }

    /// Copy only material channels. Position, enable flags and global
    /// opacity belong to the destination.
    fn copy_layer(&mut self, other: &Self, from: i32, to: i32) {
        if let Some(mask) = other.mask(from) {
            self.replace(
                &format!("Layer{to}Mask"),
                3,
                mask.bytes.clone(),
                mask.text.clone(),
            );
        }
        for channel in CHANNELS {
            if let Some(word) = other.word(&format!("Layer{from}Color{channel}")) {
                self.color(&format!("Layer{to}Color{channel}"), word);
            }
        }
    }

    pub fn extract_template(&mut self, composite: &Self, index: u32) {
        self.copy_layer(composite, index as i32, 1);
    }

    pub fn merge_templates(&mut self, templates: impl IntoIterator<Item = Self>) {
        for (layer, source) in (1..=5).zip(templates) {
            self.copy_layer(&source, 1, layer);
            self.replace(
                &format!("Layer{layer}Enabled"),
                7,
                vec![1],
                "true".to_owned(),
            );
        }
    }

    /// Search even disabled layers. An absent value on either side
    /// prevents a match, including when both are absent.
    pub fn template_index(&self, template: &Self, match_colors: bool) -> i32 {
        let Some(mask) = template.mask(1) else {
            return -1;
        };
        (1..=5)
            .find(|&layer| {
                self.mask(layer)
                    .is_some_and(|value| value.bytes == mask.bytes)
                    && (!match_colors
                        || CHANNELS.into_iter().all(|ch| {
                            template
                                .word(&format!("Layer1Color{ch}"))
                                .is_some_and(|word| {
                                    self.word(&format!("Layer{layer}Color{ch}")) == Some(word)
                                })
                        }))
            })
            .unwrap_or(-1)
    }

    /// The retail comparator reads the channel words twice from the
    /// first preset. Per-layer color differences therefore do not affect
    /// equality, unlike the explicit template-index color test.
    pub fn same_composite(&self, other: &Self) -> bool {
        if self.opacity() != other.opacity() {
            return false;
        }
        for layer in 1..=5 {
            let enabled = format!("Layer{layer}Enabled");
            let Some(active) = self.flag(&enabled) else {
                return false;
            };
            if Some(active) != other.flag(&enabled) {
                return false;
            }
            if !active {
                continue;
            }
            let (Some(a), Some(b)) = (self.mask(layer), other.mask(layer)) else {
                return false;
            };
            if a.bytes != b.bytes {
                return false;
            }
            for corner in ["UpperLeft", "LowerRight"] {
                let name = format!("Layer{layer}{corner}");
                let (Some(a), Some(b)) = (self.point(&name), other.point(&name)) else {
                    return false;
                };
                if a.into_iter().zip(b).any(|(x, y)| (x - y).abs() > 1. / 512.) {
                    return false;
                }
            }
        }
        true
    }

    fn point(&self, name: &str) -> Option<[f32; 2]> {
        let bytes = self.first(name)?.1.bytes.first_chunk::<8>()?;
        Some(std::array::from_fn(|i| {
            f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().expect("coordinate"))
        }))
    }

    fn bounds(&self, layer: Option<usize>) -> [f32; 4] {
        let prefix = layer.map_or_else(String::new, |n| format!("Layer{n}"));
        let top = self.point(&format!("{prefix}UpperLeft"));
        if top.is_none() && layer.is_none() {
            return [0.; 4];
        }
        let [x0, y0] = top.unwrap_or_default();
        let [x1, y1] = self
            .point(&format!("{prefix}LowerRight"))
            .unwrap_or_default();
        [x0, y0, x1, y1]
    }

    pub fn dimensions(&self, primary: bool) -> Vec<f32> {
        if primary {
            self.bounds(None).to_vec()
        } else {
            (1..=5).flat_map(|n| self.bounds(Some(n))).collect()
        }
    }

    pub fn set_dimensions(&mut self, values: &[f32]) {
        for (index, rect) in values.chunks_exact(4).enumerate() {
            let layer = index + 1;
            for (suffix, point) in [("UpperLeft", &rect[..2]), ("LowerRight", &rect[2..])] {
                let bytes = point.iter().flat_map(|value| value.to_le_bytes()).collect();
                self.replace(
                    &format!("Layer{layer}{suffix}"),
                    5,
                    bytes,
                    format_numbers(point),
                );
            }
        }
    }

    pub fn opacity(&self) -> u32 {
        self.word(OPACITY).unwrap_or_default()
    }

    pub fn set_opacity(&mut self, value: u32) {
        self.color(OPACITY, value);
    }

    pub fn enabled_layers(&self) -> Vec<u32> {
        (0..5)
            .filter(|i| self.flag(&format!("Layer{}Enabled", i + 1)) == Some(true))
            .collect()
    }

    /// The enable flags form a prefix. An absent flag defaults to on and
    /// the first explicitly disabled channel ends the list.
    pub fn colors(&self, layer: u32) -> Vec<u32> {
        CHANNELS
            .into_iter()
            .take_while(|ch| self.flag(&format!("Color{ch}Enabled")) != Some(false))
            .map(|ch| {
                self.word(&format!("Layer{}Color{ch}", layer as i32))
                    .unwrap_or_default()
            })
            .collect()
    }

    pub fn set_colors(&mut self, layer: u32, colors: &[u32]) {
        for (ch, &color) in CHANNELS.into_iter().zip(colors) {
            self.color(&format!("Layer{}Color{ch}", layer as i32), color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(xml: &str) -> TattooPreset {
        TattooPreset::read(xml.encode_utf16().collect())
    }

    #[test]
    fn layer_flags_return_zero_based_indices_but_color_keys_use_literal_numbers() {
        let mut p = read(
            r#"<complate name="A">
            <value key="Layer1Enabled" value="true"/>
            <value key="Layer3Enabled" value="false"/>
            <value key="Layer5Enabled" value="true"/>
            <value key="Layer1ColorR" value="1,0,0,1"/>
            <value key="Layer5ColorR" value="0,0,1,1"/>
            <value key="ColorGEnabled" value="false"/>
            <value key="ColorBEnabled" value="true"/>
            <value key="ColorAlphaMultiply" value="1,1,1,0.5"/>
        </complate>"#,
        );
        assert_eq!(p.enabled_layers(), [0, 4]);
        assert_eq!(p.colors(1), [0xffff_0000]);
        assert_eq!(p.colors(5), [0xff00_00ff]);
        assert_eq!(p.opacity(), 0x80ff_ffff);
        p.set_colors(5, &[0xff00_ff00, 7, 8, 9]);
        p.set_opacity(0x4080_00ff);
        let next = TattooPreset::read(p.into_units());
        assert_eq!(next.colors(1), [0xffff_0000]);
        assert_eq!(next.colors(5), [0xff00_ff00]);
        assert_eq!(next.opacity(), 0x4080_00ff);
        assert!(next.first("Layer5ColorG").is_none());
    }

    #[test]
    fn templates_move_the_first_layer_without_overwriting_placement() {
        fn layer(n: u32, id: u32, tint: u32) -> String {
            let mut values = format!(
                r#"<value key="Layer{n}Mask" value="key:00B2D882:00000003:{id:016x}"/><value key="Layer{n}Enabled" value="false"/>"#
            );
            for c in CHANNELS {
                values.push_str(&format!(
                    r#"<value key="Layer{n}Color{c}" value="{tint},0,0,1"/>"#
                ));
            }
            values
        }
        let design = |body: String| read(&format!(r#"<complate name="A">{body}</complate>"#));
        let base = || design(layer(1, 1, 0));
        let second = || design(layer(1, 2, 1));
        let mut composite = design(layer(1, 2, 0) + &layer(2, 3, 1) + &layer(3, 4, 1));
        assert_eq!(composite.template_index(&second(), false), 1);
        assert_eq!(composite.template_index(&second(), true), -1);
        composite.merge_templates([base(), second()]);
        let composite = TattooPreset::read(composite.into_units());
        assert_eq!(composite.enabled_layers(), [0, 1]);
        assert_eq!(composite.template_index(&second(), true), 2);
        let mut extracted = base();
        extracted.extract_template(&composite, 2);
        assert!(extracted.enabled_layers().is_empty());
        assert_eq!(extracted.template_index(&second(), true), 1);
        assert_eq!(extracted.template_index(&read("<preset/>"), false), -1);
    }

    #[test]
    fn composite_needs_all_five_flags_but_only_enabled_layer_data() {
        let xml = r#"<complate name="A">
          <value key="Layer1Enabled" value="true"/>
          <value key="Layer2Enabled" value="false"/>
          <value key="Layer3Enabled" value="false"/>
          <value key="Layer4Enabled" value="false"/>
          <value key="Layer5Enabled" value="false"/>
          <value key="Layer1Mask" value="key:00B2D882:00000003:0000000000000001"/>
          <value key="Layer1UpperLeft" value="0,0"/>
          <value key="Layer1LowerRight" value="1,1"/>
          <value key="Layer1ColorR" value="1,0,0,1"/>
          <value key="ColorAlphaMultiply" value="1,1,1,1"/>
        </complate>"#;
        let p = read(xml);
        let same = |a, b| p.same_composite(&read(&xml.replace(a, b)));
        assert!(same("1,0,0,1", "0,1,0,1"));
        assert!(same("1,1,1,1", "1,1,1,1"));
        assert!(same(r#"value="0,0""#, r#"value="0.001953125,0""#));
        assert!(!same(r#"value="0,0""#, r#"value="0.001954,0""#));
        assert!(!same("Layer5Enabled", "Unused"));
        assert!(!same("Layer1UpperLeft", "Unused"));
        assert!(!same("00000003", "00000004"));
        assert!(!same("1,1,1,1", "1,1,1,0"));
    }

    #[test]
    fn bounds_use_unrounded_pairs_and_keep_partial_layer_records() {
        let mut p = read(
            r#"<complate name="A">
            <value key="LowerRight" value="1,1"/>
            <value key="Layer1LowerRight" value="0.9,0.7"/>
            <value key="Layer2UpperLeft" value="0.123456,0.2"/>
        </complate>"#,
        );
        assert_eq!(p.dimensions(true), [0.; 4]);
        let all = p.dimensions(false);
        assert_eq!(all.len(), 20);
        assert_eq!(all[..8], [0., 0., 0.9, 0.7, 0.123456, 0.2, 0., 0.]);
        p.set_dimensions(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.6]);
        let updated = p.dimensions(false);
        assert_eq!(updated[..4], [0., 0., 0.3, 0.4]);
        assert_eq!(updated[4..], all[4..]);
        let primary = read(
            r#"<complate name="A"><value key="UpperLeft" value="0.5,0.25"/><value key="LowerRight" value="1,1"/></complate>"#,
        );
        assert_eq!(primary.dimensions(true), [0.5, 0.25, 1., 1.]);
    }

    #[test]
    fn absence_produces_zero_and_invalid_text_is_retained() {
        let p = read(r#"<complate name="A"><value key="ColorREnabled" value="false"/></complate>"#);
        assert!(p.colors(1).is_empty());
        let mut p = read("invalid");
        assert!(p.enabled_layers().is_empty());
        assert_eq!(p.colors(2), [0; 4]);
        p.set_opacity(0xff00_0000);
        assert_eq!(p.opacity(), 0);
        assert_eq!(String::from_utf16(&p.into_units()).unwrap(), "invalid");
    }
}
