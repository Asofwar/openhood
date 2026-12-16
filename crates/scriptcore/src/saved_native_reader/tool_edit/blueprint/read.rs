//! Parse a blueprint into independent local geometry. Preset declarations
//! follow their uses, so resolution takes place after the complete input.

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};
use std::{collections::BTreeMap, str::FromStr};

#[derive(Default)]
pub(super) struct Plan {
    pub(super) partitions: Vec<Partition>,
    pub(super) floors: Vec<Floor>,
    pub(super) objects: Vec<Object>,
    pub(super) curves: Vec<Curve>,
    pub(super) presets: Vec<Vec<u16>>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Style {
    pub(super) product: Tgi,
    pub(super) preset: u32,
    pub(super) custom: Option<usize>,
}

pub(super) struct Partition {
    pub(super) level: i32,
    pub(super) start: [f32; 2],
    pub(super) end: [f32; 2],
    pub(super) style: Option<Style>,
    pub(super) sides: [Option<Style>; 2],
    pub(super) post: bool,
}

pub(super) struct Floor {
    pub(super) level: i32,
    pub(super) at: [f32; 2],
    quadrant: u8,
    rotation: u8,
    pub(super) style: Option<Style>,
    pub(super) cutout: bool,
}

impl Floor {
    /// The sector mask is relative to the room axes. The pattern also
    /// carries its own orientation within the unrotated room.
    pub(super) fn rotated(&self, room_quarter: u32) -> (u8, u8) {
        let turn = room_quarter & 3;
        let mask = ((self.quadrant << turn) | (self.quadrant >> (4 - turn))) & 15;
        let quarter = ((u32::from(self.rotation) + turn) & 3) as u8;
        (mask, quarter)
    }
}

pub(super) struct Curve {
    pub(super) level: i32,
    pub(super) at: [f32; 2],
    pub(super) size: [u32; 2],
    pub(super) rotation: u8,
    pub(super) convex: bool,
    pub(super) key: Tgi,
}

pub(super) struct Object {
    pub(super) level: i32,
    pub(super) position: [f32; 3],
    pub(super) facing: f32,
    pub(super) shifted: bool,
    pub(super) style: Style,
    pub(super) parent: Option<(usize, u32)>,
}

#[derive(Default)]
struct Attributes(BTreeMap<String, String>);

impl Attributes {
    fn parse(node: &BytesStart<'_>, reader: &Reader<&[u8]>) -> Result<Self> {
        let mut attributes = Self::default();
        for attr in node.attributes() {
            let attr = attr?;
            let name = std::str::from_utf8(attr.key.as_ref())?.to_owned();
            let value = attr.decoded_and_normalized_value(
                quick_xml::XmlVersion::Implicit1_0,
                reader.decoder(),
            )?;
            attributes.0.insert(name, value.into_owned());
        }
        Ok(attributes)
    }

    fn number<T: FromStr>(&self, field: &str) -> Result<T> {
        self.0
            .get(field)
            .and_then(|s| s.trim().parse().ok())
            .with_context(|| format!("invalid blueprint {field}"))
    }

    fn optional<T: FromStr + Default>(&self, field: &str) -> Result<T> {
        if self.0.contains_key(field) {
            self.number(field)
        } else {
            Ok(T::default())
        }
    }

    fn point(&self, prefix: &str) -> Result<[f32; 2]> {
        let point = [
            self.number(&format!("{prefix}X"))?,
            self.number(&format!("{prefix}Z"))?,
        ];
        ensure!(
            point.into_iter().all(f32::is_finite),
            "invalid blueprint coordinates"
        );
        Ok(point)
    }

    fn key(&self, name: &str) -> Result<Tgi> {
        let raw = self.0.get(name).context("missing blueprint key")?;
        let mut words = raw.split(',').map(|word| word.trim().parse::<u32>());
        let mut take = || -> Result<u32> { Ok(words.next().context("short blueprint key")??) };
        let type_id = take()?;
        let group = take()?;
        let low = take()?;
        let high = take()?;
        ensure!(words.next().is_none(), "long blueprint key");
        Ok(Tgi {
            type_id,
            group,
            instance: (u64::from(high) << 32) | u64::from(low),
        })
    }

    fn style(&self, prefix: &str, field: &str) -> Result<Style> {
        let product = self.key(&format!("{prefix}{field}"))?;
        let preset = self.optional(&format!("{prefix}PresetId"))?;
        let attribute = format!("{prefix}CustomPresetIndex");
        let custom = self
            .0
            .contains_key(&attribute)
            .then(|| self.number(&attribute))
            .transpose()?;
        Ok(Style {
            product,
            preset,
            custom,
        })
    }

    fn side(&self, prefix: &str) -> Result<Option<Style>> {
        self.0
            .contains_key(&format!("{prefix}PresetProductKey"))
            .then(|| self.style(prefix, "PresetProductKey"))
            .transpose()
    }
}

impl Plan {
    pub(super) fn parse(data: &[u8]) -> Result<Self> {
        let mut reader = Reader::from_reader(data);
        let mut plan = Self::default();
        let mut depth = 0usize;
        let mut root = false;
        let mut object = None;
        loop {
            let event = reader.read_event()?;
            let open = matches!(&event, Event::Start(_));
            match event {
                Event::Start(tag) | Event::Empty(tag) => {
                    let key = tag.name();
                    let tag_name = key.as_ref();
                    if depth == 0 {
                        ensure!(!root && tag_name == b"Blueprint", "invalid blueprint root");
                        root = true;
                    } else if depth >= 2 {
                        let a = Attributes::parse(&tag, &reader)?;
                        let level = a.optional("Level")?;
                        match tag_name {
                            b"Wall" | b"Fence" | b"HalfWall" | b"Post" => {
                                let post = tag_name == b"Post";
                                let (start, end) = if post {
                                    (a.point("")?, a.point("")?)
                                } else {
                                    (a.point("Origin")?, a.point("Destination")?)
                                };
                                let style = (tag_name != b"Wall")
                                    .then(|| a.style("", "ResourceKey"))
                                    .transpose()?;
                                plan.partitions.push(Partition {
                                    level,
                                    start,
                                    end,
                                    style,
                                    sides: [a.side("LS")?, a.side("RS")?],
                                    post,
                                });
                            }
                            b"Floor" | b"Pool" => {
                                let pool = tag_name == b"Pool";
                                let quadrant: u8 = if pool { 15 } else { a.number("Quadrant")? };
                                ensure!(
                                    matches!(quadrant, 1 | 2 | 4 | 8 | 15),
                                    "invalid blueprint sector"
                                );
                                let style = (!pool)
                                    .then(|| a.style("", "PresetProductKey"))
                                    .transpose()?;
                                plan.floors.push(Floor {
                                    level,
                                    at: a.point("")?,
                                    quadrant,
                                    rotation: a.optional("Rotation")?,
                                    style,
                                    cutout: a.optional::<u8>("HasCutout")? != 0,
                                });
                            }
                            b"CurvedPool" => {
                                plan.curves.push(Curve {
                                    level,
                                    at: a.point("")?,
                                    size: [a.number("SizeX")?, a.number("SizeZ")?],
                                    rotation: a.number("Rotation")?,
                                    convex: a.number::<u8>("Convex")? != 0,
                                    key: a.key("CutoutKey")?,
                                });
                            }
                            b"Object" | b"Door" | b"Window" | b"SlottedObject" => {
                                let parent = if tag_name == b"SlottedObject" {
                                    Some((
                                        object.context("unowned slotted object")?,
                                        a.number("SlotID")?,
                                    ))
                                } else {
                                    object = open.then_some(plan.objects.len());
                                    None
                                };
                                let [x, z] = if parent.is_some() {
                                    [0.; 2]
                                } else {
                                    a.point("")?
                                };
                                let y: f32 = a.optional("Y")?;
                                let facing: f32 = a.optional("Facing")?;
                                ensure!(y.is_finite() && facing.is_finite(), "invalid object pose");
                                plan.objects.push(Object {
                                    level,
                                    position: [x, y, z],
                                    facing,
                                    shifted: a.optional::<u8>("IsDiagonalShifted")? != 0,
                                    style: a.style("", "ResourceKey")?,
                                    parent,
                                });
                            }
                            b"Preset" => {
                                let xml = a.0.get("PresetXML").context("missing preset XML")?;
                                plan.presets.push(xml.encode_utf16().collect());
                            }
                            _ => {}
                        }
                    }
                    if open {
                        depth += 1;
                    }
                }
                Event::End(tag) => {
                    if matches!(tag.name().as_ref(), b"Object" | b"Window" | b"Door") {
                        object = None;
                    }
                    depth = depth.checked_sub(1).context("blueprint nesting")?;
                }
                Event::DocType(_) => anyhow::bail!("blueprint document type"),
                Event::Eof => break,
                _ => {}
            }
        }
        ensure!(root && depth == 0, "incomplete blueprint");
        let styles = plan
            .objects
            .iter()
            .map(|o| o.style)
            .chain(plan.floors.iter().filter_map(|f| f.style))
            .chain(
                plan.partitions
                    .iter()
                    .flat_map(|p| p.sides.into_iter().flatten().chain(p.style)),
            );
        for style in styles {
            ensure!(
                style.custom.map_or(true, |n| n < plan.presets.len()),
                "missing custom preset"
            );
        }
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_link_forward_designs_and_slotted_objects() -> Result<()> {
        let plan = Plan::parse(
            br#"<Blueprint><Objects>
            <Object ResourceKey="5,6,42,1" X="2" Z="3" CustomPresetIndex="0">
              <SlottedObject ResourceKey="5,7,28,0" SlotID="123" PresetId="9"/>
            </Object></Objects><Presets><Preset PresetXML="&lt;x/&gt;"/></Presets></Blueprint>"#,
        )?;
        assert_eq!(plan.objects[0].style.product.instance, (1 << 32) + 42);
        assert_eq!(plan.objects[1].parent, Some((0, 123)));
        assert_eq!(plan.objects[1].style.preset, 9);
        assert_eq!(plan.presets[0], "<x/>".encode_utf16().collect::<Vec<_>>());
        Ok(())
    }

    #[test]
    fn bad_reference_cannot_replace_a_live_blueprint() {
        assert!(Plan::parse(
            br#"<Blueprint><Objects>
            <Object ResourceKey="5,6,42,1" X="0" Z="0" CustomPresetIndex="1"/>
        </Objects></Blueprint>"#
        )
        .is_err());
    }
}
