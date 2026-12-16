//! Movement controller and variant names. See docs/formats/locomotion.md.

use std::collections::BTreeMap;

use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};

/// The base game movement configuration.
pub const KEY: oh_dbpf::Tgi = oh_dbpf::Tgi {
    type_id: crate::types::XML,
    group: 0,
    instance: 0xE7BF_9FF6_C2C6_05C8,
};

/// One top-level definition, in the order used to resolve references.
#[derive(Debug)]
pub enum Section {
    Controller(Controller),
    Style(Style),
    Progression(Vec<StyleRef>),
}

/// One step of a walkstyle progression, before age and species filtering.
#[derive(Debug)]
pub struct StyleRef {
    pub name: String,
    pub skip_for: Option<String>,
}

/// Group of motion clips and the axes used to select among them.
#[derive(Debug)]
pub struct Controller {
    pub name: String,
    pub rig: String,
    pub classifiers: String,
    pub products: u32,
    pub clips: Vec<Clip>,
}

/// Explicit direction override for a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// A named clip in a controller. Product flags already include inheritance.
#[derive(Debug)]
pub struct Clip {
    pub name: String,
    pub products: u32,
    pub mirror: bool,
    pub pivot: bool,
    pub move_side: Option<Side>,
    pub turn_side: Option<Side>,
    pub allow_blend_up: bool,
}

/// A named movement style or the unnamed defaults.
#[derive(Debug)]
pub struct Style {
    pub name: Option<String>,
    pub products: u32,
    pub variants: Vec<Variant>,
}

/// Variant selectors and optional motion references used at route start.
#[derive(Debug)]
pub struct Variant {
    pub age: Option<String>,
    pub gender: Option<String>,
    pub species: Option<String>,
    pub direction: Option<String>,
    pub step_left: Option<String>,
    pub step_right: Option<String>,
    pub stop_left: Option<String>,
    pub stop_right: Option<String>,
    pub turn_left: Option<String>,
    pub turn_right: Option<String>,
    pub one_step: Option<String>,
    pub two_steps: Option<String>,
    pub skip_one_step: bool,
    pub skip_two_steps: bool,
    pub mirror_stop: bool,
    pub products: u32,
    pub start: Option<String>,
    pub cycle: Option<String>,
    pub stop: Option<String>,
    pub emergency_stop: Option<String>,
    pub step: Option<String>,
    pub turn: Option<String>,
    pub speed_into: Option<String>,
    pub slow_out_of: Option<String>,
    pub disable_pose_modification: bool,
}

/// Structural or field errors without a copy of the source document.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid LocomotionConfig XML")]
    Invalid,
    #[error("missing required motion name or classifier")]
    Missing,
    #[error("invalid motion product flags")]
    Products,
    #[error("LocomotionConfig XML exceeds a parser limit")]
    Limit,
}

struct Attributes(BTreeMap<Vec<u8>, String>);

impl Attributes {
    fn read(element: &BytesStart<'_>) -> Result<Self, Error> {
        let mut attributes = BTreeMap::new();
        for attribute in element.attributes() {
            let attribute = attribute.map_err(|_| Error::Invalid)?;
            let raw = std::str::from_utf8(&attribute.value).map_err(|_| Error::Invalid)?;
            let value = quick_xml::escape::unescape(raw).map_err(|_| Error::Invalid)?;
            attributes.insert(attribute.key.as_ref().to_vec(), value.into_owned());
        }
        Ok(Self(attributes))
    }

    fn take(&mut self, name: &str) -> Option<String> {
        self.0.remove(name.as_bytes())
    }

    fn required(&mut self, name: &str) -> Result<String, Error> {
        self.take(name).ok_or(Error::Missing)
    }

    fn side(&mut self, name: &str) -> Option<Side> {
        match self.take(name).as_deref() {
            Some("left") => Some(Side::Left),
            Some("right") => Some(Side::Right),
            _ => None,
        }
    }

    fn products(&mut self, inherited: u32) -> Result<u32, Error> {
        self.take("productflags").map_or(Ok(inherited), |value| {
            value.trim().parse().map_err(|_| Error::Products)
        })
    }

    fn section(mut self, tag: &[u8]) -> Result<Option<Section>, Error> {
        Ok(Some(match tag {
            b"MoveController" => {
                let Some(rig) = self.take("rig").filter(|s| !s.is_empty()) else {
                    return Ok(None);
                };
                Section::Controller(Controller {
                    name: self.required("name")?,
                    rig,
                    classifiers: self.required("classifiers")?,
                    products: self.products(1)?,
                    clips: Vec::new(),
                })
            }
            b"Style" | b"Defaults" => Section::Style(Style {
                name: (tag == b"Style")
                    .then(|| self.required("name"))
                    .transpose()?,
                products: if tag == b"Style" {
                    self.products(1)?
                } else {
                    1
                },
                variants: Vec::new(),
            }),
            _ => return Ok(None),
        }))
    }

    fn child(mut self, parent: &mut Section, tag: &[u8]) -> Result<(), Error> {
        match (parent, tag) {
            (Section::Controller(controller), b"Clip") => {
                let name = self.required("name")?;
                if name.encode_utf16().count() < 64 {
                    controller.clips.push(Clip {
                        name,
                        products: self.products(controller.products)?,
                        mirror: self.take("mirror").is_some(),
                        pivot: self.take("is_pivot").is_some(),
                        move_side: self.side("move_side"),
                        turn_side: self.side("turn_side"),
                        allow_blend_up: self.take("allow_blend_up").as_deref() != Some("false"),
                    });
                }
            }
            (Section::Style(style), b"Variant") => style.variants.push(Variant {
                age: self.take("age"),
                gender: self.take("gender"),
                species: self.take("species"),
                direction: self.take("direction"),
                step_left: self.take("stepLeft"),
                step_right: self.take("stepRight"),
                stop_left: self.take("stopLeft"),
                stop_right: self.take("stopRight"),
                turn_left: self.take("turnLeft"),
                turn_right: self.take("turnRight"),
                one_step: self.take("oneStep"),
                two_steps: self.take("twoSteps"),
                skip_one_step: self.take("skipOneStairStep").is_some(),
                skip_two_steps: self.take("skipTwoStairSteps").is_some(),
                mirror_stop: self.take("mirrorStop").is_some(),
                products: self.products(style.products)?,
                start: self.take("start"),
                cycle: self.take("cycle"),
                stop: self.take("stop"),
                emergency_stop: self.take("emergency_stop"),
                step: self.take("step"),
                turn: self.take("turn"),
                speed_into: self.take("speedinto"),
                slow_out_of: self.take("slowoutof"),
                disable_pose_modification: self.take("disablePoseModification").is_some(),
            }),
            (Section::Progression(chain), b"Style") => chain.push(StyleRef {
                name: self.required("name")?,
                skip_for: self.take("skipFor"),
            }),
            _ => {}
        }
        Ok(())
    }
}

/// Parses UTF-8 movement metadata without resolving or loading named resources.
pub fn parse(bytes: &[u8]) -> Result<Vec<Section>, Error> {
    if bytes.len() > 64 * 1024 * 1024 {
        return Err(Error::Limit);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
    let mut reader = Reader::from_str(text.strip_prefix('\u{feff}').unwrap_or(text));
    let mut rows = Vec::new();
    let mut section = None;
    let mut in_progressions = false;
    let mut depth = 0usize;
    let mut root = false;
    loop {
        let event = reader.read_event().map_err(|_| Error::Invalid)?;
        let open = matches!(&event, Event::Start(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                if depth >= 64 {
                    return Err(Error::Limit);
                }
                let attributes = Attributes::read(&tag)?;
                match depth {
                    0 if root || tag.name().as_ref() != b"LocomotionConfig" => {
                        return Err(Error::Invalid)
                    }
                    0 => root = true,
                    1 => {
                        in_progressions = open && tag.name().as_ref() == b"WalkstyleProgressions";
                        section = attributes.section(tag.name().as_ref())?;
                        if !open {
                            rows.extend(section.take());
                        }
                    }
                    2 if in_progressions && tag.name().as_ref() == b"Progression" => {
                        section = Some(Section::Progression(Vec::new()));
                        if !open {
                            rows.extend(section.take());
                        }
                    }
                    d if d == 2 + usize::from(in_progressions) => {
                        if let Some(parent) = &mut section {
                            attributes.child(parent, tag.name().as_ref())?;
                        }
                    }
                    _ => {}
                }
                depth += usize::from(open);
            }
            Event::End(_) => {
                depth = depth.checked_sub(1).ok_or(Error::Invalid)?;
                if depth == 1 + usize::from(in_progressions) {
                    rows.extend(section.take());
                }
            }
            Event::DocType(_) => return Err(Error::Invalid),
            Event::Text(text) if depth == 0 && !text.iter().all(u8::is_ascii_whitespace) => {
                return Err(Error::Invalid);
            }
            Event::CData(_) | Event::GeneralRef(_) if depth == 0 => return Err(Error::Invalid),
            Event::Eof if root && depth == 0 => return Ok(rows),
            Event::Eof => return Err(Error::Invalid),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
