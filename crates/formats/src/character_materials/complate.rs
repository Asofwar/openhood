use std::collections::BTreeMap;

use oh_dbpf::Tgi;
use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};

use super::Error;

/// A material template instance stored as XML inside an outfit or CAS part.
#[derive(Debug)]
pub struct Complate {
    pub name: String,
    pub template: Option<Tgi>,
    pub values: BTreeMap<String, String>,
    /// Named pattern inputs, with values local to the pattern template.
    pub patterns: BTreeMap<String, Pattern>,
}

/// A pattern instance nested in a CAS material.
#[derive(Debug)]
pub struct Pattern {
    pub template: Option<Tgi>,
    pub values: BTreeMap<String, String>,
}

/// A fabric under one outer clothing mask channel.
#[derive(Clone, Copy)]
pub struct PatternSlot<'a> {
    pub pattern: &'a Pattern,
    pub tiling: [f32; 2],
}

impl Complate {
    /// Returns an image property expressed as a literal resource key.
    pub fn texture(&self, property: &str) -> Option<Tgi> {
        parse_key(self.values.get(property)?)
    }

    /// Returns the ordered channel inputs for an RGB or RGBA clothing template.
    /// Returns None if the source requests any operation outside this recipe.
    pub fn clothing_patterns(&self) -> Option<[Option<PatternSlot<'_>>; 4]> {
        let channels = match self.name.as_str() {
            "CasRgbMask" => 3,
            "CasRgbaMask" => 4,
            "HairUniversal"
                if self
                    .values
                    .get("IsHat")
                    .is_some_and(|value| value.eq_ignore_ascii_case("true")) =>
            {
                4
            }
            _ => return None,
        };
        let enabled = |slot: &str| {
            self.values
                .get(slot)
                .is_some_and(|value| value.eq_ignore_ascii_case("true"))
        };
        if self
            .values
            .keys()
            .any(|key| key.starts_with("Logo") && key.ends_with(" Enabled") && enabled(key))
            || enabled("UsesTransparency")
        {
            return None;
        }
        let mut slots = [None; 4];
        for (channel, name) in ["Pattern A", "Pattern B", "Pattern C", "Pattern D"]
            .into_iter()
            .take(channels)
            .enumerate()
        {
            if !enabled(&format!("{name} Enabled")) {
                continue;
            }
            let pattern = self.patterns.get(name)?;
            let tiling = self
                .values
                .get(&format!("{name} Tiling"))
                .map_or(Some([1., 1.]), |value| components(value))?;
            slots[channel] = Some(PatternSlot { pattern, tiling });
        }
        Some(slots)
    }

    /// Returns enabled full-image stencils in template order.
    pub fn clothing_stencils(&self) -> Option<Vec<Tgi>> {
        let mut stencils = Vec::new();
        for channel in ['A', 'B', 'C', 'D', 'E', 'F'] {
            let name = format!("Stencil {channel}");
            if !self
                .values
                .get(&format!("{name} Enabled"))
                .is_some_and(|value| value.eq_ignore_ascii_case("true"))
            {
                continue;
            }
            if self
                .values
                .get(&format!("{name} Rotation"))
                .map_or(Some(0.), |value| value.trim().parse::<f32>().ok())
                != Some(0.)
                || self
                    .values
                    .get(&format!("{name} Tiling"))
                    .map_or(Some([1., 1.]), |value| components(value))
                    != Some([1., 1.])
            {
                return None;
            }
            stencils.push(self.texture(&name)?);
        }
        Some(stencils)
    }
}

pub(super) fn components<const N: usize>(value: &str) -> Option<[f32; N]> {
    let mut values = value.split(',');
    let mut result = [0.; N];
    for component in &mut result {
        *component = values.next()?.trim().parse::<f32>().ok()?;
        if !component.is_finite() {
            return None;
        }
    }
    values.next().is_none().then_some(result)
}

pub(super) fn parse_key(value: &str) -> Option<Tgi> {
    value.trim().strip_prefix("key:")?.parse().ok()
}

/// Reads the direct value children of the top-level material template instance.
pub fn parse_complate(utf16le: &[u8]) -> Result<Option<Complate>, Error> {
    if utf16le.is_empty() {
        return Ok(None);
    }
    if utf16le.len() % 2 != 0 {
        return Err(Error::Invalid("CAS material UTF-16LE length"));
    }
    let units = utf16le
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect::<Vec<_>>();
    let text = String::from_utf16(&units).map_err(|_| Error::Invalid("CAS material UTF-16LE"))?;
    let mut reader = Reader::from_str(text.trim_start_matches('\u{feff}'));
    let mut stack: Vec<Vec<u8>> = Vec::new();
    let mut result = None;
    let mut pattern: Option<String> = None;
    loop {
        let event = reader
            .read_event()
            .map_err(|_| Error::Invalid("CAS material XML"))?;
        let opens = matches!(event, Event::Start(_));
        match event {
            Event::Start(element) | Event::Empty(element) => {
                if stack.len() >= 32 {
                    return Err(Error::Invalid("CAS material XML nesting"));
                }
                let name = element.name();
                if stack.as_slice() == [b"preset".as_slice()] && name.as_ref() == b"complate" {
                    if result.is_some() {
                        return Err(Error::Invalid("multiple CAS material templates"));
                    }
                    let (name, key) = attributes(&element, b"name", b"reskey")?;
                    result = Some(Complate {
                        name,
                        template: parse_key(&key),
                        values: BTreeMap::new(),
                        patterns: BTreeMap::new(),
                    });
                } else if stack.as_slice() == [b"preset".as_slice(), b"complate"]
                    && name.as_ref() == b"pattern"
                {
                    let (slot, key) = attributes(&element, b"variable", b"reskey")?;
                    let entry = result
                        .as_mut()
                        .ok_or(Error::Invalid("missing CAS material template"))?;
                    entry.patterns.insert(
                        slot.clone(),
                        Pattern {
                            template: parse_key(&key),
                            values: BTreeMap::new(),
                        },
                    );
                    if opens {
                        pattern = Some(slot);
                    }
                } else if stack.as_slice() == [b"preset".as_slice(), b"complate"]
                    && name.as_ref() == b"value"
                {
                    let (key, value) = attributes(&element, b"key", b"value")?;
                    let entry = result
                        .as_mut()
                        .ok_or(Error::Invalid("missing CAS material template"))?;
                    entry.values.insert(key, value);
                } else if stack.as_slice() == [b"preset".as_slice(), b"complate", b"pattern"]
                    && name.as_ref() == b"value"
                {
                    let (key, value) = attributes(&element, b"key", b"value")?;
                    let entry = result
                        .as_mut()
                        .zip(pattern.as_ref())
                        .and_then(|(material, slot)| material.patterns.get_mut(slot))
                        .ok_or(Error::Invalid("missing CAS pattern"))?;
                    entry.values.insert(key, value);
                }
                if opens {
                    stack.push(name.as_ref().to_vec());
                }
            }
            Event::End(_) => {
                if stack.as_slice() == [b"preset".as_slice(), b"complate", b"pattern"] {
                    pattern = None;
                }
                stack
                    .pop()
                    .ok_or(Error::Invalid("CAS material XML close tag"))?;
            }
            Event::DocType(_) => return Err(Error::Invalid("CAS material document type")),
            Event::Eof if stack.is_empty() => {
                return result
                    .map(Some)
                    .ok_or(Error::Invalid("missing CAS material template"))
            }
            Event::Eof => return Err(Error::Invalid("unclosed CAS material XML")),
            _ => {}
        }
    }
}

fn attributes(
    element: &BytesStart<'_>,
    first: &[u8],
    second: &[u8],
) -> Result<(String, String), Error> {
    let (mut first_value, mut second_value) = (None, None);
    for attribute in element.attributes() {
        let attribute = attribute.map_err(|_| Error::Invalid("CAS material XML attribute"))?;
        let target = match attribute.key.as_ref() {
            key if key == first => &mut first_value,
            key if key == second => &mut second_value,
            _ => continue,
        };
        *target = Some(
            attribute
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map_err(|_| Error::Invalid("CAS material XML attribute value"))?
                .into_owned(),
        );
    }
    first_value
        .zip(second_value)
        .ok_or(Error::Invalid("missing CAS material XML attribute"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_template_texture_keys_and_leaves_nested_values_scoped() {
        let xml = r#"<preset><complate name="Fabric" reskey="key:0333406C:00000000:0000000000000001">
          <value key="Multiplier" value="key:00B2D882:00000000:0000000000000002"/>
          <pattern variable="Pattern A" reskey="key:0333406C:00000000:0000000000000003"><value key="Multiplier" value="different"/></pattern>
          <value key="Label" value="a&amp;b"/>
        </complate></preset>"#;
        let data = xml
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let preset = parse_complate(&data).unwrap().unwrap();
        assert_eq!(preset.name, "Fabric");
        assert_eq!(preset.template.unwrap().instance, 1);
        assert_eq!(preset.texture("Multiplier").unwrap().instance, 2);
        assert_eq!(preset.values["Label"], "a&b");
        assert_eq!(preset.patterns["Pattern A"].template.unwrap().instance, 3);
        assert_eq!(
            preset.patterns["Pattern A"].values["Multiplier"],
            "different"
        );
        assert!(preset.texture("Overlay").is_none());
        assert!(parse_complate(&data[..data.len() - 1]).is_err());
    }
}
