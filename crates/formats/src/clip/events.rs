use super::{float, records, word, Error};

const HEADER: usize = 20;
const RECORD: usize = 28;
const TYPE: u32 = 0xc1e4_0000;
/// Values up to this one count as zero. An interval then takes its default,
/// and an opacity hides its object.
const ZERO: f32 = 1. / 65536.;

/// What an event asks its listener to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EventKind {
    Parent,
    Unparent,
    Sound,
    Script,
    Effect,
    Visibility,
    CreateProp,
    DestroyProp,
    StopEffect,
}

impl EventKind {
    fn of(word: u32) -> Option<Self> {
        Some(match word.wrapping_sub(TYPE) {
            1 => Self::Parent,
            2 => Self::Unparent,
            3 => Self::Sound,
            4 => Self::Script,
            5 => Self::Effect,
            6 => Self::Visibility,
            8 => Self::CreateProp,
            9 => Self::DestroyProp,
            10 => Self::StopEffect,
            _ => return None,
        })
    }

    /// Bytes after the name, the oldest table version that has the type, and
    /// the flags of a record that sets none.
    fn layout(self) -> (usize, u32, u32) {
        match self {
            Self::Parent => (80, 0, 0x46),
            Self::Unparent => (4, 0, 0x26),
            Self::Sound => (128, 0x103, 0),
            Self::Script => (0, 0, 6),
            Self::Effect => (24, 0x101, 0),
            Self::Visibility => (4, 0, 2),
            Self::CreateProp => (16, 0, 0),
            Self::DestroyProp => (4, 0, 2),
            Self::StopEffect => (8, 0, 2),
        }
    }
}

/// What a [`EventKind::Parent`] event attaches, and where.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attachment {
    /// Name hash of the role whose object is attached.
    pub child: u32,
    /// Name hash of the role whose object holds it.
    pub parent: u32,
    /// Name hash of the holder's bone.
    pub bone: u32,
    /// The axes of the attached object and its origin, relative to the bone.
    pub axes: [[f32; 3]; 3],
    pub origin: [f32; 3],
}

/// The visual effect an [`EventKind::Effect`] event starts, and where. The
/// event's name is the name of the effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectStart {
    /// Name hash the effect is kept under until an event stops it.
    pub start: u32,
    /// Name hash of the role whose object carries the effect.
    pub target: u32,
    /// Name hash of the carrier's bone.
    pub bone: u32,
}

/// One timed event of a clip.
#[derive(Clone, Debug, PartialEq)]
pub struct Event<'a> {
    pub kind: EventKind,
    pub id: u32,
    /// Seconds from the start of the clip.
    pub time: f32,
    /// Interval before the event. It never reaches past the clip's start.
    pub lead: f32,
    /// Second interval of the record. Its use is not established.
    pub tail: f32,
    /// Flags after the rules of the table's version were applied.
    pub flags: u32,
    pub name: &'a [u8],
    /// Data of this event type, not decoded.
    pub payload: &'a [u8],
}

impl Event<'_> {
    /// The event is delivered even when playback stops before its time.
    pub fn survives_stop(&self) -> bool {
        self.flags & 4 != 0
    }

    /// The original sends such an event only with an option of its animation
    /// service that nothing turns on.
    pub fn disabled(&self) -> bool {
        self.flags & 0x10 != 0
    }

    /// A parent event keeps the link it replaces, and an unparent event
    /// brings that link back.
    pub fn restores(&self) -> bool {
        self.flags & 0x20 != 0
    }

    /// The attached object takes the slot at the bone for itself.
    pub fn occupies(&self) -> bool {
        self.flags & 0x40 != 0
    }

    /// The data of a parent event. `None` for the other types.
    pub fn attachment(&self) -> Option<Attachment> {
        if self.kind != EventKind::Parent {
            return None;
        }
        let name = |index: usize| word(self.payload, index * 4, "event role").ok();
        let mut rows = [[0.; 3]; 4];
        for (row, values) in rows.iter_mut().enumerate() {
            for (column, value) in values.iter_mut().enumerate() {
                let offset = 16 + row * 16 + column * 4;
                *value = float(self.payload, offset, "event matrix").ok()?;
            }
        }
        let [x, y, z, origin] = rows;
        Some(Attachment {
            child: name(0)?,
            parent: name(1)?,
            bone: name(2)?,
            axes: [x, y, z],
            origin,
        })
    }

    /// The data of an effect event. `None` for the other types.
    pub fn effect(&self) -> Option<EffectStart> {
        if self.kind != EventKind::Effect {
            return None;
        }
        let name = |index: usize| word(self.payload, index * 4, "event effect").ok();
        Some(EffectStart {
            start: name(2)?,
            target: name(3)?,
            bone: name(4)?,
        })
    }

    /// Name hash of the role an unparent or destroy event acts on, or of the
    /// effect that is stopped. `None` for the other types.
    pub fn role(&self) -> Option<u32> {
        matches!(
            self.kind,
            EventKind::Unparent | EventKind::DestroyProp | EventKind::StopEffect
        )
        .then(|| word(self.payload, 0, "event role").ok())
        .flatten()
    }

    /// The name in a sound event, without its zero byte. `None` for the other
    /// types.
    pub fn sound(&self) -> Option<&[u8]> {
        if self.kind != EventKind::Sound {
            return None;
        }
        self.payload.split(|&byte| byte == 0).next()
    }

    /// Whether a visibility event shows its object or hides it. The stored
    /// opacity only says that much. `None` for the other types.
    pub fn shows(&self) -> Option<bool> {
        if self.kind != EventKind::Visibility {
            return None;
        }
        float(self.payload, 0, "event opacity")
            .ok()
            .map(|opacity| opacity > ZERO)
    }
}

/// Events of a clip in the order they are delivered.
#[derive(Debug, Default, PartialEq)]
pub struct Events<'a> {
    pub version: u32,
    /// Number of records the table declares.
    pub declared: u32,
    pub events: Vec<Event<'a>>,
    /// Why the rest of the table was dropped. The records before the bad one
    /// stay valid.
    pub stopped: Option<Error>,
}

/// Reads the optional event table of a CLIP resource. A clip without one has
/// no events. A bad or unknown record ends the table but does not fail it,
/// because a record's length depends on its type.
pub fn parse_events(data: &[u8]) -> Result<Events<'_>, Error> {
    let header = records(data, 0, 1, 40, "CLIP header")?;
    if word(header, 0, "CLIP type")? != crate::types::CLIP {
        return Err(Error::Invalid("CLIP type"));
    }
    let offset = word(header, 24, "event table offset")? as usize;
    if offset == 0 {
        return Ok(Events::default());
    }
    let start = 24usize
        .checked_add(offset)
        .filter(|&start| start >= header.len())
        .ok_or(Error::Invalid("event table offset"))?;
    let table = data
        .get(start..)
        .ok_or(Error::Truncated("event table header"))?;
    let table = records(table, 0, 1, HEADER, "event table header").map(|_| table)?;
    if !table.starts_with(b"=CE=") {
        return Err(Error::Invalid("event table signature"));
    }
    let version = word(table, 4, "event table version")?;
    let declared = word(table, 8, "event count")?;
    let size = word(table, 12, "event data size")? as usize;
    let offset = word(table, 16, "event data offset")? as usize;
    let mut result = Events {
        version,
        declared,
        ..Events::default()
    };
    if declared == 0 {
        return Ok(result);
    }
    let start = 16usize
        .checked_add(offset)
        .filter(|&start| start >= HEADER)
        .ok_or(Error::Invalid("event data offset"))?;
    let mut rest = records(table, start, size, 1, "event data")?;
    for _ in 0..declared {
        match event(rest, version) {
            Ok((event, tail)) => {
                result.events.push(event);
                rest = tail;
            }
            Err(error) => {
                result.stopped = Some(error);
                break;
            }
        }
    }
    // Records of one moment keep the order of the table.
    result.events.sort_by(|a, b| a.time.total_cmp(&b.time));
    Ok(result)
}

fn event(data: &[u8], version: u32) -> Result<(Event<'_>, &[u8]), Error> {
    let kind = word(data, 0, "event type")?;
    let kind = EventKind::of(kind).ok_or(Error::Event(kind))?;
    let (payload, since, default_flags) = kind.layout();
    if version < since {
        return Err(Error::Invalid("event type for the table version"));
    }
    let time = float(data, 8, "event time")?;
    let interval = |offset, default| {
        float(data, offset, "event interval")
            .map(|value| if value > ZERO { value } else { default })
    };
    let default_lead = match kind {
        EventKind::Sound => 0.3,
        EventKind::Effect | EventKind::StopEffect => 0.,
        _ => 1. / 120.,
    };
    let lead = interval(12, default_lead)?.min(time);
    let tail = interval(16, 1. / 30.)?;
    let mut flags = word(data, 20, "event flags")?;
    if version < 0x102 {
        flags |= default_flags;
    }
    if version < 0x104 {
        match kind {
            EventKind::Parent | EventKind::Unparent | EventKind::Script => flags |= 0x104,
            _ => flags &= !0x104,
        }
    }
    let length = word(data, 24, "event name length")? as usize;
    let name = records(data, RECORD, length, 1, "event name")?;
    // The name ends with a zero byte and is padded to a whole word.
    let start = RECORD + (length / 4 + 1) * 4;
    let end = start + payload;
    let payload = data.get(start..end).ok_or(Error::Truncated("event data"))?;
    Ok((
        Event {
            kind,
            id: word(data, 4, "event identifier")?,
            time,
            lead,
            tail,
            flags,
            name,
            payload,
        },
        &data[end..],
    ))
}
