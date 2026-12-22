//! Built-in event name modifiers resolve the emitter and the optional target
//! independently. The first name is a surface, the second a source type.
use super::{rooms, saved_frame_lot, READERS};
use oh_formats::{objd, types};
use quick_xml::{events::Event, Reader};
use std::sync::OnceLock;

#[derive(Default)]
struct Object {
    surface: String,
    source: String,
    channels: [Option<String>; 2],
}

fn pattern(key: oh_dbpf::Tgi) -> Option<String> {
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

fn object(id: u64) -> Option<Object> {
    let (catalog, preset) = {
        let readers = READERS.lock().ok()?;
        let world = &readers.active.as_ref()?.world;
        let item = world.get(world.handle_for_guid(id)?)?;
        (item.catalog?, item.preset)
    };
    if catalog.type_id != types::OBJD {
        return Some(Object::default());
    }
    let data = crate::object_factory::saved_or_catalog(catalog).ok()??;
    let fields = objd::sound_types(&data).ok()?;
    let mut result = Object {
        surface: fields.surface,
        source: fields.source,
        ..Default::default()
    };
    if !fields.fixed {
        let material = preset
            .and_then(|p| crate::object_factory::saved_or_catalog(p).ok().flatten())
            .and_then(|bytes| objd::design_inputs(&bytes).ok())
            .or_else(|| objd::parse(&data).ok()?.materials.into_iter().next());
        if let Some(material) = material {
            for (dst, key) in result
                .channels
                .iter_mut()
                .zip(material.templates.iter().skip(1))
            {
                *dst = pattern(*key);
            }
        }
    }
    Some(result)
}

fn floor(id: u64) -> Option<String> {
    let position = READERS
        .lock()
        .ok()?
        .active
        .as_ref()?
        .world
        .world_pose(id)?
        .position;
    let (package, lot) = saved_frame_lot(position).ok()??;
    let mut readers = READERS.lock().ok()?;
    rooms::surface::resolve(readers.active.as_mut()?, &package, lot, position).ok()?
}

#[derive(Default)]
pub(crate) struct Pair {
    pub owner: u64,
    pub target: Option<u64>,
    source: OnceLock<Option<Object>>,
    destination: OnceLock<Option<Object>>,
    floor: OnceLock<String>,
}

impl Pair {
    pub(crate) fn new(owner: u64, target: Option<u64>) -> Self {
        Self {
            owner,
            target,
            ..Self::default()
        }
    }

    pub(crate) fn suffix(&self, key: u32) -> Option<String> {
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
            None if target && channel != 3 => self
                .floor
                .get_or_init(|| floor(self.owner).unwrap_or_default()),
            None => "",
        };
        Some(text.chars().take(31).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
