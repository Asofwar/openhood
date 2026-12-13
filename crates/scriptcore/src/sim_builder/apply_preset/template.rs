//! Resolve a design against its templates before reserving any texture keys.

use std::collections::BTreeMap;

use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{parse_comp, CompNode, Recipe},
    types,
};

use super::{expression, hash, step};

type Fields = BTreeMap<u32, String>;

pub(super) struct Template {
    source: CompNode,
    fields: Fields,
    slots: Vec<String>,
    variable: Option<String>,
    patterns: Vec<Template>,
}

pub(super) struct Destination {
    pub(super) name: u32,
    pub(super) specular: bool,
    pub(super) recipe: Recipe,
}

fn attr<'a>(node: &'a CompNode, key: &str) -> Option<&'a str> {
    node.attributes
        .iter()
        .rev()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.as_str())
}

fn named<'a>(node: &'a CompNode, tag: &'static str) -> impl Iterator<Item = &'a CompNode> {
    node.children
        .iter()
        .filter(move |n| n.tag.eq_ignore_ascii_case(tag))
}

fn resource_key(design: &CompNode) -> Option<Tgi> {
    if let Some(raw) = attr(design, "reskey") {
        let key = expression::key(raw)?;
        if key.instance != 0 {
            return (key.type_id != 0).then_some(key);
        }
    }
    Some(Tgi {
        type_id: types::XML,
        group: 0,
        instance: crate::clip_ids::name_hash(attr(design, "name")?.as_bytes()),
    })
}

fn resolve(fields: &Fields, text: &str) -> Option<String> {
    expression::expand(text, |name| {
        fields.get(&hash(name)).map_or("", String::as_str)
    })
}

fn part_flags(part: &str) -> u32 {
    match hash(part) {
        0xdd91_919d => 1, // hair
        0x70e4_7550 => 2, // scalp
        0xa0c0_0292 => 4, // face
        0x406c_cc4a | 0x6dfe_676d | 0x83ab_c1b0 | 0xab17_4c0f | 0xe864_ba60 => 8,
        0x6444_6265 | 0xf4e2_4e0d => 16,
        0xa676_c459 | 0xcadc_ff9a => 31,
        _ => 0,
    }
}

impl Template {
    pub(super) fn read(xml: &[u16], load: &impl Fn(Tgi) -> Option<CompNode>) -> Option<Self> {
        let utf8 = String::from_utf16(xml).ok()?;
        let root = parse_comp(utf8.as_bytes()).ok()?;
        let design = if root.tag.eq_ignore_ascii_case("complate") {
            &root
        } else {
            named(&root, "complate").next()?
        };
        Self::bind(design, load)
    }

    fn bind(design: &CompNode, load: &impl Fn(Tgi) -> Option<CompNode>) -> Option<Self> {
        let source = load(resource_key(design)?)?;
        if !source.tag.eq_ignore_ascii_case("complate") || attr(&source, "name").is_none() {
            return None;
        }
        // The template reader validates the operation names before any
        // design-specific enable switches or pattern keys are evaluated.
        for operation in named(&source, "texturePart")
            .flat_map(|part| named(part, "destination"))
            .flat_map(|target| named(target, "step"))
        {
            if let Some(name) = attr(operation, "type") {
                step::operation(name)?;
            }
        }
        // Attributes and parameters share a case-insensitive name table.
        // Parameter defaults can themselves use earlier definitions.
        let mut fields = Fields::new();
        for (key, value) in &source.attributes {
            if ![
                "name",
                "type",
                "category",
                "patternSize",
                "reskey",
                "surfaceMaterial",
            ]
            .iter()
            .any(|reserved| key.eq_ignore_ascii_case(reserved))
            {
                fields.insert(hash(key), value.clone());
            }
        }
        let mut slots = Vec::new();
        for param in named(&source, "variables").flat_map(|group| named(group, "param")) {
            let name = resolve(&fields, attr(param, "name")?)?;
            let default = resolve(&fields, attr(param, "default").unwrap_or(""))?;
            fields.insert(hash(&name), default);
            if attr(param, "type") == Some("pattern") {
                slots.push(name);
            }
        }
        for entry in named(design, "value") {
            // The two attribute values are consumed in document order.
            let [(_, name), (_, value), ..] = entry.attributes.as_slice() else {
                return None;
            };
            fields.insert(hash(name), expression::value(value)?);
        }
        let patterns = named(design, "pattern")
            .map(|child| Self::bind(child, load))
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            source,
            fields,
            slots,
            variable: attr(design, "variable").map(str::to_owned),
            patterns,
        })
    }

    fn pattern_id(&self, slot: &str) -> u32 {
        let prefix = self
            .fields
            .get(&hash("daeFileName"))
            .map_or("", String::as_str);
        hash(&format!("{prefix}{slot}"))
    }

    pub(super) fn pattern_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.slots.iter().map(|slot| self.pattern_id(slot))
    }

    pub(super) fn compile(&self, keys: &BTreeMap<u32, Tgi>) -> Option<Vec<Destination>> {
        let mut out = Vec::new();
        self.destinations(None, keys, &mut out)?;
        Some(out)
    }

    fn destinations(
        &self,
        parent: Option<&Self>,
        keys: &BTreeMap<u32, Tgi>,
        out: &mut Vec<Destination>,
    ) -> Option<()> {
        let pattern_size = u32::from(
            attr(&self.source, "patternSize").is_some_and(|s| s.eq_ignore_ascii_case("large")),
        );
        for texture in named(&self.source, "texturePart") {
            let part = resolve(&self.fields, attr(texture, "part").unwrap_or(""))?;
            let part_type = part_flags(&part);
            for target in named(texture, "destination") {
                let mut steps = Vec::new();
                for operation in named(target, "step") {
                    let enabled = resolve(&self.fields, attr(operation, "enabled").unwrap_or(""))?;
                    if enabled.eq_ignore_ascii_case("false") {
                        continue;
                    }
                    let mut attributes = Vec::new();
                    for (key, raw) in &operation.attributes {
                        if key.eq_ignore_ascii_case("type") {
                            attributes.push((key.clone(), raw.clone()));
                        } else if !raw.is_empty() {
                            attributes.push((key.clone(), resolve(&self.fields, raw)?));
                        }
                    }
                    steps.push(step::build(&attributes, keys)?);
                }
                let (name, specular) =
                    if let (Some(parent), Some(slot)) = (parent, self.variable.as_deref()) {
                        let id = parent.pattern_id(slot);
                        keys.get(&id)?;
                        (id, false)
                    } else {
                        let name = attr(&self.source, "name")?;
                        let texture = attr(target, "textureName")
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        (
                            hash(&format!("{name}_{part}_{texture}")),
                            texture.contains("spec"),
                        )
                    };
                out.push(Destination {
                    name,
                    specular,
                    recipe: Recipe {
                        version: 8,
                        pattern_size,
                        part_type,
                        steps,
                        embedded: Vec::new(),
                    },
                });
            }
        }
        for pattern in &self.patterns {
            pattern.destinations(Some(self), keys, out)?;
        }
        Some(())
    }
}
