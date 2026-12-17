//! Writer for the binary Complate payload shared by Model and lot presets.
//! The caller serializes key ordinals in its own surrounding table.

use super::{read, resource_key, Material, NULL_KEY};
use crate::objd::Error;
use oh_dbpf::Tgi;

#[derive(Default)]
struct Writer {
    data: Vec<u8>,
    keys: Vec<Tgi>,
}

impl Writer {
    fn key(&mut self, key: Tgi) -> Result<(), Error> {
        let ordinal = match self.keys.iter().position(|&v| v == key) {
            Some(index) => index,
            None => {
                let count = self.keys.len();
                if count >= usize::from(u8::MAX) {
                    return Err(Error::Invalid("too many inline material references"));
                }
                self.keys.push(key);
                count
            }
        };
        self.data.push(ordinal as u8);
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), Error> {
        let len = text.len();
        match len {
            0 => self.data.push(0),
            1..=0x3f => self.data.push(0x80 | len as u8),
            0x40..=0x3fff => self.data.extend([0xc0 | (len >> 8) as u8, len as u8]),
            _ => return Err(Error::Invalid("inline material string length")),
        }
        self.data.extend_from_slice(text.as_bytes());
        Ok(())
    }

    fn count(&mut self, count: usize) -> Result<(), Error> {
        let count = u32::try_from(count).map_err(|_| Error::Invalid("inline material count"))?;
        self.data.extend(count.to_le_bytes());
        Ok(())
    }

    fn node(&mut self, mut node: Material) -> Result<(), Error> {
        self.key(node.resource)?;
        self.text(&node.name)?;
        self.text(&node.variable)?;
        self.count(node.values.len())?;
        node.values.sort_by_key(|v| v.order);
        for value in node.values {
            if value.name.is_empty() {
                return Err(Error::Invalid("empty inline property name"));
            }
            self.text(&value.name)?;
            self.data.push(value.kind as u8);
            match value.kind {
                1 => self.text(&value.text)?,
                2 | 4..=7 => self.data.extend(value.bytes),
                3 => self.key(resource_key(&value.text).ok_or(Error::Invalid("inline key"))?)?,
                _ => return Err(Error::Invalid("inline property type")),
            }
        }
        self.count(node.patterns.len())?;
        for child in node.patterns {
            self.node(child)?;
        }
        Ok(())
    }
}

/// Encode UTF-16 design XML as a binary Complate and a local reference list.
/// The result excludes the enclosing preset version, flags and length fields.
pub fn encode_inline_design(xml: &[u16]) -> Result<(Vec<u8>, Vec<Tgi>), Error> {
    let text = String::from_utf16(xml).map_err(|_| Error::Invalid("inline material UTF-16"))?;
    let node = read(&text).ok_or(Error::Invalid("inline material XML"))?;
    if node.resource == NULL_KEY {
        return Err(Error::Invalid("inline material has no template"));
    }
    let mut writer = Writer::default();
    writer.data.extend(0x42u16.to_le_bytes());
    writer.data.extend(0u32.to_le_bytes());
    writer.data.extend(4u32.to_le_bytes());
    writer.node(node)?;
    writer.data.extend(0u32.to_le_bytes());
    let size = u32::try_from(writer.data.len() - 10)
        .map_err(|_| Error::Invalid("inline material payload length"))?;
    writer.data[2..6].copy_from_slice(&size.to_le_bytes());
    Ok((writer.data, writer.keys))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objd::{design_presets_equal, inline_design_xml, parse_inline_material};

    #[test]
    fn inline_round_trip_shares_keys_across_nested_patterns() {
        let xml: Vec<_> = format!(
            r#"<preset><complate name="A" reskey="key:0333406c:0:21">
            <value key="Opacity" value="0.5"/>
            <value key="Color" value="1,0,1,1"/>
            <value key="Multiplier" value="key:00b2d882:0:beef"/>
            <value key="Label" value="{}"/>
            <pattern name="B" variable="A" reskey="key:0333406c:0:21">
            <value key="Flag" value="true"/>
            <value key="Tiling" value="2,1"/>
            <value key="Offset" value="0.25,-2,1"/>
            <value key="Map" value="key:00b2d882:0:beef"/>
            </pattern></complate></preset>"#,
            "т".repeat(90)
        )
        .encode_utf16()
        .collect();
        let (data, keys) = encode_inline_design(&xml).unwrap();
        assert_eq!(keys.len(), 2);
        let decoded = inline_design_xml(&data, &keys).unwrap();
        assert!(design_presets_equal(Some(&xml), Some(&decoded)));
        assert_eq!(
            parse_inline_material(&data, &keys).unwrap().diffuse,
            [keys[1]]
        );
        assert!(inline_design_xml(&data, &keys[..1]).is_err());
    }

    #[test]
    fn refuses_unrepresentable_references_and_overlong_text() {
        let mut writer = Writer::default();
        for instance in 0..255 {
            writer
                .key(Tgi {
                    instance,
                    ..NULL_KEY
                })
                .unwrap();
        }
        writer.key(NULL_KEY).unwrap();
        assert!(writer
            .key(Tgi {
                instance: 255,
                ..NULL_KEY
            })
            .is_err());
        assert!(writer.text(&"a".repeat(0x4000)).is_err());
        assert!(encode_inline_design(&[0xd800]).is_err());
    }
}
