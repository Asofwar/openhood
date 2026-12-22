//! Built-in event name modifiers resolve the emitter and the optional target
//! independently. The first name is a surface, the second a source type.
use super::{footsteps, READERS};
use crate::sound_modifiers::Word;
use oh_formats::{objd, types};
use quick_xml::{events::Event, Reader};
use std::sync::OnceLock;

#[derive(Default)]
struct Object {
    surface: String,
    source: String,
    channels: [Option<String>; 2],
}

/// The material a pattern is named after.
pub(super) fn pattern(key: oh_dbpf::Tgi) -> Option<String> {
    let bytes = crate::object_factory::saved_or_catalog(key).ok()??;
    let mut xml = Reader::from_reader(bytes.as_ref());
    loop {
        match xml.read_event().ok()? {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"complate" => {
                let attr = e.try_get_attribute("surfaceMaterial").ok()??;
                let value = attr
                    .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, xml.decoder())
                    .ok()?
                    .to_ascii_lowercase();
                return (!value.is_empty() && value != "unknown").then_some(value);
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

type Catalog = (std::borrow::Cow<'static, [u8]>, Option<oh_dbpf::Tgi>);

/// The product of an object and its current design.
fn catalog(id: u64) -> Option<Catalog> {
    let (key, preset) = {
        let readers = READERS.read().ok()?;
        let world = &readers.active.as_ref()?.world;
        let item = world.get(world.handle_for_guid(id)?)?;
        (item.catalog?, item.preset)
    };
    if key.type_id != types::OBJD {
        return Some((Default::default(), None));
    }
    Some((crate::object_factory::saved_or_catalog(key).ok()??, preset))
}

fn object(id: u64) -> Option<Object> {
    let (data, preset) = catalog(id)?;
    if data.is_empty() {
        return Some(Object::default());
    }
    let fields = objd::sound_types(&data).ok()?;
    let mut result = Object {
        surface: fields.surface,
        source: fields.source,
        ..Default::default()
    };
    if !fields.fixed {
        for (dst, key) in result.channels.iter_mut().zip(patterns(&data, preset)) {
            *dst = pattern(key);
        }
    }
    Some(result)
}

/// The patterns of an object's design, by channel.
fn patterns(data: &[u8], preset: Option<oh_dbpf::Tgi>) -> Vec<oh_dbpf::Tgi> {
    let material = preset
        .and_then(|p| crate::object_factory::saved_or_catalog(p).ok().flatten())
        .and_then(|bytes| objd::design_inputs(&bytes).ok())
        .or_else(|| objd::parse(data).ok()?.materials.into_iter().next());
    // The first template is the material itself.
    material.map_or_else(Vec::new, |m| m.templates.into_iter().skip(1).collect())
}

/// The word of a rug under a walker. Its pattern counts even where the
/// product fixes the surface for other sounds.
pub(super) fn covering(id: u64) -> Option<String> {
    let (data, preset) = catalog(id)?;
    let named = patterns(&data, preset)
        .first()
        .and_then(|key| pattern(*key));
    named.or_else(|| Some(objd::sound_types(&data).ok()?.surface).filter(|s| !s.is_empty()))
}

#[derive(Default)]
pub(crate) struct Pair {
    pub owner: u64,
    pub target: Option<u64>,
    source: OnceLock<Option<Object>>,
    destination: OnceLock<Option<Object>>,
    /// The word of the ground under the owner, `None` if it is unknown.
    floor: OnceLock<Option<String>>,
    wearer: OnceLock<Option<footsteps::Wearer>>,
}

impl Pair {
    pub(crate) fn new(owner: u64, target: Option<u64>) -> Self {
        Self {
            owner,
            target,
            ..Self::default()
        }
    }

    fn floor(&self) -> Option<&str> {
        self.floor
            .get_or_init(|| footsteps::known(self.owner, "floor", footsteps::floor))
            .as_deref()
    }

    fn wearer(&self) -> Option<&footsteps::Wearer> {
        self.wearer
            .get_or_init(|| footsteps::known(self.owner, "outfit", footsteps::wearer))
            .as_ref()
    }

    /// What the modifier `key` does to the name, if OpenHood answers it.
    pub(crate) fn word(&self, key: u32) -> Option<Word> {
        let word = match key {
            footsteps::FLOOR => self.floor().map(str::to_owned),
            footsteps::FOOTWEAR => {
                let snow = self.floor() == Some(footsteps::SNOW);
                self.wearer().map(|w| w.footwear(snow).to_owned())
            }
            footsteps::TACK => self.wearer().map(|w| w.tack().to_owned()),
            // A bell keeps its name. Without one there is nothing to hear.
            footsteps::TAGS if self.wearer().is_some_and(|w| w.has_tags()) => return None,
            footsteps::TAGS => None,
            _ => return self.suffix(key).map(Word::Append),
        };
        Some(word.map_or(Word::Silence, Word::Append))
    }

    fn suffix(&self, key: u32) -> Option<String> {
        let (target, channel) = match key {
            0xc3ef_c3c5 => (false, 3),
            0x0c1f_fd3d => (true, 3),
            0x68ec_5250 => (false, 0),
            0x227c_b358 => (true, 0),
            0x68ec_5253 => (false, 1),
            0x227c_b35b => (true, 1),
            0x62e9_7157 => (false, 2),
            0x4a36_6cff => (true, 2),
            _ => return None,
        };
        let item = if target {
            self.destination
                .get_or_init(|| self.target.and_then(object))
        } else {
            self.source.get_or_init(|| object(self.owner))
        };
        let dynamic = item
            .as_ref()
            .and_then(|i| i.channels.get(channel))
            .and_then(Option::as_ref);
        if let Some(material) = dynamic {
            return Some(material.clone());
        }
        let text = match item {
            Some(item) if channel == 3 => &item.source,
            Some(item) => &item.surface,
            None if target && channel != 3 => self.floor().unwrap_or_default(),
            None => "",
        };
        Some(text.chars().take(31).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_step_names_the_floor_and_then_the_shoes_or_is_silent() {
        let step = |floor: Option<&str>| {
            let pair = Pair::new(3, None);
            pair.floor.get_or_init(|| floor.map(str::to_owned));
            pair.wearer.get_or_init(|| Some(Default::default()));
            [footsteps::FLOOR, footsteps::FOOTWEAR].map(|key| pair.word(key))
        };
        let words = |a: &str, b: &str| [a, b].map(|w| Some(Word::Append(w.into())));
        assert_eq!(step(Some("wood")), words("wood", "bare"));
        assert_eq!(step(Some("snow")), words("snow", "sim"));
        assert_eq!(step(None)[0], Some(Word::Silence));
        assert_eq!(Pair::new(3, None).word(5), None);
    }

    #[test]
    fn emitter_and_target_are_independent_and_mediator_skips_the_channels() {
        let pair = Pair::new(3, Some(5));
        pair.source.get_or_init(|| {
            Some(Object {
                surface: "one".into(),
                ..Object::default()
            })
        });
        pair.destination.get_or_init(|| {
            Some(Object {
                surface: "two".into(),
                source: "three".into(),
                channels: [Some("four".into()), None],
            })
        });
        assert_eq!(pair.suffix(0x68ec_5250).as_deref(), Some("one"));
        assert_eq!(pair.suffix(0x0c1f_fd3d).as_deref(), Some("three"));
        assert_eq!(pair.suffix(0x227c_b358).as_deref(), Some("four"));
        assert_eq!(pair.suffix(0x4a36_6cff).as_deref(), Some("two"));
        assert!(pair.suffix(5).is_none());
    }
}
