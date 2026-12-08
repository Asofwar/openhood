use quick_xml::{events::Event, Reader};
use thiserror::Error;

const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_DEPTH: usize = 64;

/// Documented Motives XML resource key.
pub const KEY: oh_dbpf::Tgi = oh_dbpf::Tgi {
    type_id: crate::types::XML,
    group: 0,
    instance: 0x08CB_212A_FA11_1A92,
};

/// Independently parsed numeric attributes from one unqualified motive entry.
#[derive(Default, Debug, PartialEq)]
pub struct MotiveTuning {
    pub initial_min: Option<f64>,
    pub initial_max: Option<f64>,
    pub decay_value: Option<f64>,
}

/// Generic Energy and Fun records supported by the host profile adapter.
#[derive(Default, Debug, PartialEq)]
pub struct Motives {
    pub energy: Option<MotiveTuning>,
    pub engagement: Option<MotiveTuning>,
}

/// Motives document errors. Errors contain no source text.
#[derive(Debug, Error)]
pub enum Error {
    #[error("malformed or unsupported Motives XML")]
    Invalid,
    #[error("Motives XML exceeds a parser limit")]
    Limit,
    #[error("duplicate unqualified motive")]
    Duplicate,
}

/// Reads finite numbers from plain UTF-8 Motives XML without IO or DTD processing.
pub fn parse_motives(input: &[u8]) -> Result<Motives, Error> {
    if input.len() > MAX_BYTES {
        return Err(Error::Limit);
    }
    let text = std::str::from_utf8(input).map_err(|_| Error::Invalid)?;
    let mut reader = Reader::from_str(text);
    let mut result = Motives::default();
    let mut parents = Vec::new();
    let mut root_seen = false;
    loop {
        let event = reader.read_event().map_err(|_| Error::Invalid)?;
        let is_start = matches!(&event, Event::Start(_));
        match event {
            Event::Start(element) | Event::Empty(element) => {
                if parents.is_empty() && std::mem::replace(&mut root_seen, true) {
                    return Err(Error::Invalid);
                }
                if parents.len() == MAX_DEPTH {
                    return Err(Error::Limit);
                }
                let is_motive = element.name().as_ref() == b"Motive";
                let tuning = element.name().as_ref() == b"Tuning" && parents.last() == Some(&true);
                let mut attributes = Attributes::default();
                for attribute in element.attributes() {
                    let attribute = attribute.map_err(|_| Error::Invalid)?;
                    if tuning {
                        attributes.read(attribute.key.as_ref(), attribute.value.as_ref());
                    }
                }
                if tuning {
                    attributes.apply(&mut result)?;
                }
                if is_start {
                    parents.push(is_motive);
                }
            }
            Event::End(_) => {
                parents.pop().ok_or(Error::Invalid)?;
            }
            Event::Text(text)
                if parents.is_empty() && !text.iter().all(u8::is_ascii_whitespace) =>
            {
                return Err(Error::Invalid);
            }
            Event::CData(_) | Event::GeneralRef(_) if parents.is_empty() => {
                return Err(Error::Invalid);
            }
            Event::DocType(_) => return Err(Error::Invalid),
            Event::Eof if root_seen && parents.is_empty() => return Ok(result),
            Event::Eof => return Err(Error::Invalid),
            _ => {}
        }
    }
}

#[derive(Default)]
struct Attributes {
    kind: Option<Kind>,
    all_ages: bool,
    unqualified_trait: bool,
    qualified: bool,
    numbers: MotiveTuning,
}

enum Kind {
    Energy,
    Fun,
}

impl Attributes {
    fn read(&mut self, key: &[u8], value: &[u8]) {
        match key {
            b"kind" if value == b"Energy" => self.kind = Some(Kind::Energy),
            b"kind" if value == b"Fun" => self.kind = Some(Kind::Fun),
            b"ageSpecificity" => self.all_ages = value == b"All",
            b"traitSpecificity" => self.unqualified_trait = value == b"Unknown",
            b"speciesSpecificity" | b"codeVersions" => self.qualified = true,
            b"initialMin" => self.numbers.initial_min = finite(value),
            b"initialMax" => self.numbers.initial_max = finite(value),
            b"decayValue" => self.numbers.decay_value = finite(value),
            _ => {}
        }
    }

    fn apply(self, result: &mut Motives) -> Result<(), Error> {
        if self.qualified || !self.all_ages || !self.unqualified_trait {
            return Ok(());
        }
        let slot = match self.kind {
            Some(Kind::Energy) => &mut result.energy,
            Some(Kind::Fun) => &mut result.engagement,
            None => return Ok(()),
        };
        if slot.is_some() {
            return Err(Error::Duplicate);
        }
        *slot = Some(self.numbers);
        Ok(())
    }
}

fn finite(value: &[u8]) -> Option<f64> {
    let parsed = std::str::from_utf8(value)
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()?;
    parsed.is_finite().then_some(parsed)
}
