use thiserror::Error;

use super::NativePayloads;

/// Native type of a route object in the saved world.
pub const ROUTE_TYPE: u32 = 0x0535_970A;
/// Native type of a route goal list in the saved world.
pub const ROUTE_GOAL_TYPE: u32 = 0x0535_96FB;

pub(super) const POINT: u32 = 0x0721_6AB6;
pub(super) const LOT: u32 = 0x0721_6ABF;
pub(super) const RADIAL: u32 = 0x0721_6A82;
pub(super) const SLOTS: u32 = 0x0721_6AAD;

/// Saved native route, retaining serialized fields whose runtime meaning is still unknown.
#[derive(Debug, PartialEq)]
pub struct Route {
    pub initial_arrays: [Vec<u32>; 2],
    pub object_fields: [u64; 2],
    pub following_array: Vec<u32>,
    pub routing_words: [u32; 3],
    pub filter_words: [u32; 4],
    pub filter: Filter,
    pub flags: u32,
    pub matrix: Option<[f32; 16]>,
    pub goal_ordinal: Option<usize>,
    pub positions: Vec<[f32; 4]>,
    pub position_objects: Vec<u64>,
    pub position_flag: Option<bool>,
    pub final_word: u32,
}

impl Route {
    /// Validates the goal reference against the same native payload table.
    pub fn linked_goal(&self, payloads: &NativePayloads<'_>) -> Result<Option<RouteGoal>, Error> {
        self.goal_ordinal
            .map(|ordinal| {
                let payload = payloads
                    .get(ordinal)
                    .filter(|payload| payload.type_id == ROUTE_GOAL_TYPE)
                    .ok_or(Error::InvalidGoalLink(ordinal))?;
                parse_goal(payload.bytes)
            })
            .transpose()
    }
}

/// Route filter record with the fields of version 5.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    /// Primary and secondary option banks, followed by the follower's lock key.
    pub leading_objects: [u64; 3],
    /// Lock keys in their original order, then owners ignored along the route.
    pub leading_lists: [Vec<u64>; 2],
    /// Preferred portal GUID.
    pub trailing_object: u64,
    /// Owners ignored when turning at the end of the route.
    pub trailing_list: Vec<u64>,
}

/// A persisted route goal list and its destination records.
#[derive(Clone, Debug, PartialEq)]
pub struct RouteGoal {
    pub destination_version: u32,
    pub destinations: Vec<Destination>,
    pub trailing_word: u32,
    pub trailing_objects: [u64; 2],
    pub trailing_values: Vec<f32>,
}

/// Fields common to all persisted destination variants.
#[derive(Clone, Debug, PartialEq)]
pub struct Destination {
    pub tag: u32,
    pub weight: f32,
    pub score_function_weights: Vec<f32>,
    pub shape: DestinationShape,
}

/// Type-specific destination fields in their serialized order.
#[derive(Clone, Debug, PartialEq)]
pub enum DestinationShape {
    Point {
        position: [f32; 3],
        direction: [f32; 3],
    },
    Lot {
        lot_id: u64,
    },
    Radial {
        cone_vector: [f32; 3],
        center_point: [f32; 3],
        target_id: u64,
        facing_preference: u32,
        cone_angle_radians: f32,
        min_radius: f32,
        max_radius: f32,
        preferred_radius: f32,
        preferred_spacing: f32,
        vertical_raycast_offset: f32,
    },
    SlotArray {
        object_fields: [u64; 2],
        slot_type: u32,
        flag: bool,
        slots: Vec<(u32, f32)>,
    },
}

/// Failure to decode an observed route layout or resolve its ordinal.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("truncated saved {0}")]
    Truncated(&'static str),
    #[error("unsupported {kind} version {version}")]
    Version { kind: &'static str, version: u32 },
    #[error("invalid route section marker, expected {expected:#010x}, got {actual:#010x}")]
    Marker { expected: u32, actual: u32 },
    #[error("invalid saved {0} count")]
    Count(&'static str),
    #[error("invalid native goal reference {0}")]
    InvalidReference(i32),
    #[error("native payload slot {0} is not a route goal")]
    InvalidGoalLink(usize),
    #[error("unsupported destination type {0:#010x}")]
    DestinationType(u32),
    #[error("trailing bytes in saved {0}")]
    Trailing(&'static str),
}

/// Decodes a routing route using its counted sections.
///
/// Saves hold version 8, installed worlds also 4 and 6. A field that an older
/// version does not hold is zero or empty.
pub fn parse_route(bytes: &[u8]) -> Result<Route, Error> {
    let mut input = Reader::new(bytes, "route");
    let version = input.version(&[4, 6, 8])?;

    let initial_arrays = [
        input.counted(4, Reader::word)?,
        input.counted(4, Reader::word)?,
    ];
    let object_fields = input.objects()?;
    let following_array = input.counted(4, Reader::word)?;
    let routing_words = input.words()?;

    input.marker(0x0538_3C7F)?;
    let [first, second, third] = input.words()?;
    let fourth = if version >= 7 { input.word()? } else { 0 };
    let filter_words = [first, second, third, fourth];
    let filter = parse_filter(&mut input)?;

    input.marker(0x0538_3D30)?;
    let flags = input.word()?;
    let matrix = (flags & 0x18 != 0).then(|| input.floats()).transpose()?;
    let goal_ordinal = if flags & 1 != 0 {
        let ordinal = i32::from_le_bytes(input.take()?);
        match ordinal {
            -1 => None,
            0.. => Some(ordinal as usize),
            _ => return Err(Error::InvalidReference(ordinal)),
        }
    } else {
        None
    };

    input.marker(0x0538_3DC9)?;
    let count = if version >= 5 {
        let count = i32::from_le_bytes(input.take()?);
        usize::try_from(count).map_err(|_| Error::Count(input.kind))?
    } else {
        0
    };
    // Version 6 holds three floats of a position, and what the game then has
    // in the fourth is not known.
    if version < 7 && count != 0 {
        return Err(Error::Version {
            kind: "route position",
            version,
        });
    }
    let positions = input.records(count, 16, Reader::floats)?;
    let position_objects = input.records(count, 8, Reader::object)?;
    let position_flag = (count != 0).then(|| input.boolean()).transpose()?;
    let final_word = if version >= 8 { input.word()? } else { 0 };
    input.finish()?;

    Ok(Route {
        initial_arrays,
        object_fields,
        following_array,
        routing_words,
        filter_words,
        filter,
        flags,
        matrix,
        goal_ordinal,
        positions,
        position_objects,
        position_flag,
        final_word,
    })
}

fn parse_filter(input: &mut Reader<'_>) -> Result<Filter, Error> {
    let version = u32::from(input.half()?);
    if !(1..=5).contains(&version) {
        return Err(Error::Version {
            kind: "route filter",
            version,
        });
    }
    let primary = match version {
        1 => input.word()?.into(),
        _ => input.object()?,
    };
    let secondary = if version >= 5 { input.object()? } else { 0 };
    Ok(Filter {
        leading_objects: [primary, secondary, input.object()?],
        leading_lists: [
            input.counted(8, Reader::object)?,
            input.counted(8, Reader::object)?,
        ],
        trailing_object: if version >= 3 { input.object()? } else { 0 },
        trailing_list: if version >= 4 {
            input.counted(8, Reader::object)?
        } else {
            Vec::new()
        },
    })
}

/// Decodes a routing goal version 6 with its four registered destination variants.
///
/// Saves hold destinations of version 4, installed worlds also 2. The slots of
/// an older version have no type and no flag. The result counts as version 4.
pub fn parse_goal(bytes: &[u8]) -> Result<RouteGoal, Error> {
    let mut input = Reader::new(bytes, "route goal");
    input.version(&[6])?;
    let destination_version = input.word()?;
    let count = input.word()? as usize;
    if !(2..=4).contains(&destination_version) {
        return Err(Error::Version {
            kind: "route goal destination",
            version: destination_version,
        });
    }
    let destinations = (0..input.fitting(count, 24)?)
        .map(|_| parse_destination(&mut input, destination_version))
        .collect::<Result<_, _>>()?;
    let trailing_word = input.word()?;
    let trailing_objects = input.objects()?;
    let trailing_values = input.counted(4, Reader::float)?;
    input.finish()?;
    Ok(RouteGoal {
        destination_version: 4,
        destinations,
        trailing_word,
        trailing_objects,
        trailing_values,
    })
}

fn parse_destination(input: &mut Reader<'_>, version: u32) -> Result<Destination, Error> {
    let type_id = input.word()?;
    let tag = input.word()?;
    let weight = input.float()?;
    let score_function_weights = input.counted(4, Reader::float)?;
    let shape = match type_id {
        POINT => DestinationShape::Point {
            position: input.floats()?,
            direction: input.floats()?,
        },
        LOT => DestinationShape::Lot {
            lot_id: input.object()?,
        },
        RADIAL => DestinationShape::Radial {
            cone_vector: input.floats()?,
            center_point: input.floats()?,
            target_id: input.object()?,
            facing_preference: input.word()?,
            cone_angle_radians: input.float()?,
            min_radius: input.float()?,
            max_radius: input.float()?,
            preferred_radius: input.float()?,
            preferred_spacing: input.float()?,
            vertical_raycast_offset: input.float()?,
        },
        SLOTS => DestinationShape::SlotArray {
            object_fields: input.objects()?,
            slot_type: if version >= 3 { input.word()? } else { 0 },
            flag: version >= 4 && input.boolean()?,
            slots: input.counted(8, |reader| Ok((reader.word()?, reader.float()?)))?,
        },
        _ => return Err(Error::DestinationType(type_id)),
    };
    Ok(Destination {
        tag,
        weight,
        score_function_weights,
        shape,
    })
}

struct Reader<'a> {
    remaining: &'a [u8],
    kind: &'static str,
}

impl<'a> Reader<'a> {
    fn new(remaining: &'a [u8], kind: &'static str) -> Self {
        Self { remaining, kind }
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (bytes, remaining) = self
            .remaining
            .split_first_chunk()
            .ok_or(Error::Truncated(self.kind))?;
        self.remaining = remaining;
        Ok(*bytes)
    }

    fn half(&mut self) -> Result<u16, Error> {
        self.take().map(u16::from_le_bytes)
    }

    fn word(&mut self) -> Result<u32, Error> {
        self.take().map(u32::from_le_bytes)
    }

    fn object(&mut self) -> Result<u64, Error> {
        self.take().map(u64::from_le_bytes)
    }

    fn float(&mut self) -> Result<f32, Error> {
        self.take().map(f32::from_le_bytes)
    }

    fn boolean(&mut self) -> Result<bool, Error> {
        let [flag] = self.take()?;
        Ok(flag != 0)
    }

    fn floats<const N: usize>(&mut self) -> Result<[f32; N], Error> {
        self.array(Reader::float, 0.0)
    }

    fn words<const N: usize>(&mut self) -> Result<[u32; N], Error> {
        self.array(Reader::word, 0)
    }

    fn objects<const N: usize>(&mut self) -> Result<[u64; N], Error> {
        self.array(Reader::object, 0)
    }

    fn array<const N: usize, T: Copy>(
        &mut self,
        read: fn(&mut Self) -> Result<T, Error>,
        initial: T,
    ) -> Result<[T; N], Error> {
        let mut values = [initial; N];
        for value in &mut values {
            *value = read(self)?;
        }
        Ok(values)
    }

    fn version(&mut self, known: &[u32]) -> Result<u32, Error> {
        let version = u32::from(self.half()?);
        if known.contains(&version) {
            Ok(version)
        } else {
            Err(Error::Version {
                kind: self.kind,
                version,
            })
        }
    }

    fn marker(&mut self, expected: u32) -> Result<(), Error> {
        let actual = self.word()?;
        if actual == expected {
            Ok(())
        } else {
            Err(Error::Marker { expected, actual })
        }
    }

    /// The count, if so many records of at least this width can follow.
    fn fitting(&self, count: usize, min_width: usize) -> Result<usize, Error> {
        if count > self.remaining.len() / min_width {
            return Err(Error::Count(self.kind));
        }
        Ok(count)
    }

    fn records<T>(
        &mut self,
        count: usize,
        min_width: usize,
        read: fn(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        (0..self.fitting(count, min_width)?)
            .map(|_| read(self))
            .collect()
    }

    fn counted<T>(
        &mut self,
        min_width: usize,
        read: fn(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        let count = self.word()? as usize;
        self.records(count, min_width, read)
    }

    fn finish(&self) -> Result<(), Error> {
        if self.remaining.is_empty() {
            Ok(())
        } else {
            Err(Error::Trailing(self.kind))
        }
    }
}
