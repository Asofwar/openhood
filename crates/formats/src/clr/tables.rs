use super::{short, slice, word, Error, Streams};

const TABLE_COUNT: usize = 45;
const INVALID: usize = TABLE_COUNT;

#[derive(Clone, Copy)]
enum Column {
    Short,
    Word,
    String,
    Guid,
    Blob,
    Row(usize),
    List(usize, usize),
    Coded(u8, &'static [usize]),
}

use Column::*;

const TYPE_DEF_OR_REF: Column = Coded(2, &[2, 1, 27]);
const HAS_CONSTANT: Column = Coded(2, &[4, 8, 23]);
const HAS_ATTRIBUTE: Column = Coded(
    5,
    &[
        6, 4, 1, 2, 8, 9, 10, 0, 14, 23, 20, 17, 26, 27, 32, 35, 38, 39, 40, 42, 44, 43,
    ],
);
const HAS_MARSHAL: Column = Coded(1, &[4, 8]);
const HAS_SECURITY: Column = Coded(2, &[2, 6, 32]);
const MEMBER_REF_PARENT: Column = Coded(3, &[2, 1, 26, 6, 27]);
const HAS_SEMANTICS: Column = Coded(1, &[20, 23]);
const METHOD: Column = Coded(1, &[6, 10]);
const MEMBER_FORWARDED: Column = Coded(1, &[4, 6]);
const IMPLEMENTATION: Column = Coded(2, &[38, 35, 39]);
const ATTRIBUTE_TYPE: Column = Coded(3, &[INVALID, INVALID, 6, 10]);
const RESOLUTION_SCOPE: Column = Coded(2, &[0, 26, 35, 1]);
const TYPE_OR_METHOD: Column = Coded(1, &[2, 6]);

// Table order and column types are defined in ECMA-335 II.22 and II.24.2.6.
const SCHEMAS: [&[Column]; TABLE_COUNT] = [
    &[Short, String, Guid, Guid, Guid], // Module
    &[RESOLUTION_SCOPE, String, String],
    &[
        Word,
        String,
        String,
        TYPE_DEF_OR_REF,
        List(3, 4),
        List(5, 6),
    ],
    &[Row(4)],
    &[Short, String, Blob],
    &[Row(6)],
    &[Word, Short, Short, String, Blob, List(7, 8)],
    &[Row(8)],
    &[Short, Short, String],
    &[Row(2), TYPE_DEF_OR_REF],
    &[MEMBER_REF_PARENT, String, Blob],
    &[Short, HAS_CONSTANT, Blob],
    &[HAS_ATTRIBUTE, ATTRIBUTE_TYPE, Blob],
    &[HAS_MARSHAL, Blob],
    &[Short, HAS_SECURITY, Blob],
    &[Short, Word, Row(2)],
    &[Word, Row(4)],
    &[Blob],
    &[Row(2), List(19, 20)],
    &[Row(20)],
    &[Short, String, TYPE_DEF_OR_REF],
    &[Row(2), List(22, 23)],
    &[Row(23)],
    &[Short, String, Blob],
    &[Short, Row(6), HAS_SEMANTICS],
    &[Row(2), METHOD, METHOD],
    &[String],
    &[Blob],
    &[Short, MEMBER_FORWARDED, String, Row(26)],
    &[Word, Row(4)],
    &[Word, Word],
    &[Word],
    &[Word, Short, Short, Short, Short, Word, Blob, String, String],
    &[Word],
    &[Word, Word, Word],
    &[Short, Short, Short, Short, Word, Blob, String, String, Blob],
    &[Word, Row(35)],
    &[Word, Word, Word, Row(35)],
    &[Word, String, Blob],
    &[Word, Word, String, String, IMPLEMENTATION],
    &[Word, Word, String, IMPLEMENTATION],
    &[Row(2), Row(2)],
    &[Short, Short, TYPE_OR_METHOD, String],
    &[METHOD, Blob],
    &[Row(42), TYPE_DEF_OR_REF],
];

pub(super) struct Tables<'a> {
    data: &'a [u8],
    strings: &'a [u8],
    blobs: &'a [u8],
    heap_sizes: u8,
    counts: [usize; TABLE_COUNT],
    starts: [usize; TABLE_COUNT],
    widths: [usize; TABLE_COUNT],
}

impl<'a> Tables<'a> {
    pub(super) fn new(streams: Streams<'a>) -> Result<Self, Error> {
        if streams.delta {
            return Err(Error::Invalid("CLI metadata delta"));
        }
        let data = streams.tables;
        let header = slice(data, 0, 24, "CLI tables header")?;
        let valid = u64::from_le_bytes(*header[8..].first_chunk().unwrap());
        if valid >> TABLE_COUNT != 0 {
            return Err(Error::Invalid("unsupported CLI metadata table"));
        }
        let mut tables = Self {
            data,
            strings: streams.strings,
            blobs: streams.blobs.unwrap_or_default(),
            heap_sizes: header[6],
            counts: [0; TABLE_COUNT],
            starts: [0; TABLE_COUNT],
            widths: [0; TABLE_COUNT],
        };
        let mut offset = 24;
        for (id, count) in tables.counts.iter_mut().enumerate() {
            if valid & (1 << id) != 0 {
                *count = word(data, offset, "CLI table row count")? as usize;
                offset += 4;
            }
        }
        if tables.heap_sizes & 0x40 != 0 {
            slice(data, offset, 4, "CLI tables extra data")?;
            offset += 4;
        }
        for (id, schema) in SCHEMAS.iter().enumerate() {
            let width = schema
                .iter()
                .map(|&column| tables.width(column))
                .sum::<usize>();
            let size = width
                .checked_mul(tables.counts[id])
                .ok_or(Error::Invalid("CLI table size"))?;
            slice(data, offset, size, "CLI table rows")?;
            tables.starts[id] = offset;
            tables.widths[id] = width;
            offset += size;
        }
        Ok(tables)
    }

    fn width(&self, column: Column) -> usize {
        match column {
            Short => 2,
            Word => 4,
            String | Guid | Blob => {
                let mask = match column {
                    String => 1,
                    Guid => 2,
                    _ => 4,
                };
                if self.heap_sizes & mask != 0 {
                    4
                } else {
                    2
                }
            }
            List(ptr, target) => self.width(Row(self.list_table(ptr, target))),
            Row(table) => index_width(self.counts[table] >= 1 << 16),
            Coded(bits, tags) => index_width(
                tags.iter()
                    .any(|&table| table != INVALID && self.counts[table] >= 1 << (16 - bits)),
            ),
        }
    }

    fn list_table(&self, pointer: usize, target: usize) -> usize {
        if self.counts[pointer] == 0 {
            target
        } else {
            pointer
        }
    }

    pub(super) fn list(
        &self,
        pointer: usize,
        target: usize,
        start: usize,
        stop: Option<usize>,
    ) -> Result<impl Iterator<Item = Result<usize, Error>> + '_, Error> {
        let table = self.list_table(pointer, target);
        let end = stop.unwrap_or(self.counts[table] + 1);
        if start == 0 || start > end || end > self.counts[table] + 1 {
            return Err(Error::Invalid("CLI list range"));
        }
        Ok((start..end).map(move |id| {
            if table == target {
                Ok(id)
            } else {
                Ok(self.row::<1>(table, id)?[0])
            }
        }))
    }

    pub(super) fn row<const N: usize>(&self, table: usize, id: usize) -> Result<[usize; N], Error> {
        if id == 0 || id > self.counts[table] || N > SCHEMAS[table].len() {
            return Err(Error::Invalid("CLI row index"));
        }
        let mut offset = self.starts[table] + (id - 1) * self.widths[table];
        let mut values = [0; N];
        for (value, &column) in values.iter_mut().zip(SCHEMAS[table]) {
            let width = self.width(column);
            *value = if width == 4 {
                word(self.data, offset, "CLI column")? as usize
            } else {
                usize::from(short(self.data, offset, "CLI column")?)
            };
            offset += width;
        }
        Ok(values)
    }

    pub(super) fn ids(&self, table: usize) -> std::ops::RangeInclusive<usize> {
        1..=self.counts[table]
    }

    pub(super) fn string(&self, index: usize) -> Result<&'a str, Error> {
        if index == 0 {
            return Ok("");
        }
        super::string(
            self.strings
                .get(index..)
                .ok_or(Error::Invalid("CLI string index"))?,
            "CLI string",
        )
    }

    pub(super) fn blob(&self, index: usize) -> Result<&'a [u8], Error> {
        if index == 0 {
            return Ok(&[]);
        }
        let mut data = self
            .blobs
            .get(index..)
            .ok_or(Error::Invalid("CLI blob index"))?;
        let size = compressed(&mut data)?.0;
        data.get(..size as usize)
            .ok_or(Error::Truncated("CLI blob"))
    }
}

fn index_width(wide: bool) -> usize {
    if wide {
        4
    } else {
        2
    }
}

/// Unsigned compressed integer and the number of payload bits used.
pub(super) fn compressed(data: &mut &[u8]) -> Result<(u32, u32), Error> {
    let first = byte(data)?;
    let (mut value, bytes, bits) = match first {
        0..=0x7f => (u32::from(first), 0, 7),
        0x80..=0xbf => (u32::from(first & 0x3f), 1, 14),
        0xc0..=0xdf => (u32::from(first & 0x1f), 3, 29),
        _ => return Err(Error::Invalid("CLI compressed integer")),
    };
    for _ in 0..bytes {
        value = (value << 8) | u32::from(byte(data)?);
    }
    Ok((value, bits))
}

pub(super) fn byte(data: &mut &[u8]) -> Result<u8, Error> {
    let (&value, rest) = data
        .split_first()
        .ok_or(Error::Truncated("CLI signature"))?;
    *data = rest;
    Ok(value)
}
