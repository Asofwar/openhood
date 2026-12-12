//! Legacy Granny Oodle1 arithmetic-coded LZ sections.
//!
//! Adapted from Rasetsuu/blendergranny, revision
//! aec91bbd8e244d82277d1f5435dc20feff3086f9 (MIT). See oodle1.LICENSE.

const TOTAL: u32 = 1 << 14;
const LENGTHS: usize = 65;

pub(super) fn decompress(input: &[u8], stops: [usize; 3]) -> Option<Vec<u8>> {
    let [first_16, first_8, size] = stops;
    if first_16 > first_8 || first_8 > size {
        return None;
    }
    let mut output = Vec::new();
    if size == 0 {
        return Some(output);
    }
    let (headers, encoded) = input.split_at_checked(36)?;
    let mut stream = Arithmetic::new(encoded)?;
    output.try_reserve_exact(size).ok()?;
    for (header, stop) in headers.chunks_exact(12).zip(stops) {
        if output.len() < stop {
            Block::new(header)?.decode(&mut stream, &mut output, stop, size)?;
        }
    }
    (output.len() == size).then_some(output)
}

struct Arithmetic<'a> {
    input: &'a [u8],
    range: u32,
    code: u32,
    carry: u32,
    padding: u8,
}

impl<'a> Arithmetic<'a> {
    fn new(input: &'a [u8]) -> Option<Self> {
        let (&first, input) = input.split_first()?;
        Some(Self {
            input,
            range: 128,
            code: u32::from(first >> 1),
            carry: u32::from(first & 1),
            padding: 0,
        })
    }

    fn prepare(&mut self, total: u32) -> Option<(u32, u32)> {
        if total == 0 || self.range == 0 {
            return None;
        }
        while self.range <= 0x80_0000 {
            let byte = if let Some((&byte, rest)) = self.input.split_first() {
                self.input = rest;
                byte
            } else {
                // The final range code is extended with zero bits.
                self.padding += 1;
                if self.padding > 4 {
                    return None;
                }
                0
            };
            self.code = (self.code << 8) | (self.carry << 7) | u32::from(byte >> 1);
            self.carry = u32::from(byte & 1);
            self.range <<= 8;
        }
        let unit = self.range / total;
        (unit != 0).then(|| ((self.code / unit).min(total - 1), unit))
    }

    fn choose(&mut self, unit: u32, start: u32, end: u32, total: u32) -> Option<()> {
        let offset = unit * start;
        self.code = self.code.checked_sub(offset)?;
        self.range = if end < total {
            unit * end.checked_sub(start)?
        } else {
            self.range.checked_sub(offset)?
        };
        (self.range != 0).then_some(())
    }

    fn uniform(&mut self, total: u32) -> Option<u32> {
        let (symbol, unit) = self.prepare(total)?;
        self.choose(unit, symbol, symbol + 1, total)?;
        Some(symbol)
    }
}

#[derive(Clone, Copy)]
struct Entry {
    count: u32,
    symbol: u32,
}

struct Model {
    entries: Vec<Entry>,
    boundaries: Vec<u32>,
    expected: usize,
    total: u32,
    refresh_at: u32,
    refresh_step: u32,
    max_step: u32,
    rescale_at: u32,
}

impl Model {
    fn new(max: u32, expected: u32) -> Self {
        let rescale_at = (max * 32).clamp(256, 15160);
        let max_step = (max * 2).clamp(128, (rescale_at / 2 - 32).max(128));
        Self {
            entries: vec![Entry {
                count: 4,
                symbol: 0,
            }],
            boundaries: vec![0, TOTAL],
            expected: expected as usize,
            total: 4,
            refresh_at: 8,
            refresh_step: 4,
            max_step,
            rescale_at,
        }
    }

    fn reduce_counts(&mut self) {
        self.entries[0].count /= 2;
        self.total = self.entries[0].count;
        let mut highest = 0;
        let mut index = 1;
        while index < self.entries.len() {
            if self.entries[index].count <= 1 {
                self.entries.swap_remove(index);
                continue;
            }
            self.entries[index].count /= 2;
            self.total += self.entries[index].count;
            if highest == 0 || self.entries[index].count > self.entries[highest].count {
                highest = index;
            }
            index += 1;
        }
        if highest != 0 {
            let last = self.entries.len() - 1;
            self.entries.swap(highest, last);
        }
        if self.entries.len() - 1 != self.expected && self.entries[0].count == 0 {
            self.entries[0].count = 1;
            self.total += 1;
        }
    }

    fn refresh(&mut self) {
        if self.refresh_at >= self.rescale_at {
            self.reduce_counts();
        }
        let multiplier = TOTAL * 8 / self.total.max(1);
        let mut sum = 0;
        self.boundaries.clear();
        for entry in &self.entries {
            self.boundaries.push(sum);
            sum += entry.count * multiplier / 8;
        }
        self.boundaries.push(TOTAL);
        let step = self.refresh_step * 2;
        if step <= self.max_step {
            self.refresh_step = step;
        }
        self.refresh_at = self.total + step.min(self.max_step);
    }

    fn decode(&mut self, stream: &mut Arithmetic<'_>, literal_count: u32) -> Option<u32> {
        if self.total >= self.refresh_at {
            self.refresh();
        }
        let (needle, unit) = stream.prepare(TOTAL)?;
        let index = self.boundaries.partition_point(|&bound| bound <= needle) - 1;
        stream.choose(
            unit,
            self.boundaries[index],
            self.boundaries[index + 1],
            TOTAL,
        )?;
        self.entries[index].count += 1;
        self.total += 1;
        if index != 0 {
            return Some(self.entries[index].symbol);
        }

        let cached = self.boundaries.len() - 1;
        let pending = self.entries.len() - cached;
        if pending != 0 && stream.uniform(2)? == 1 {
            let index = cached + stream.uniform(pending as u32)? as usize;
            self.entries[index].count += 2;
            self.total += 2;
            return Some(self.entries[index].symbol);
        }
        let symbol = stream.uniform(literal_count)?;
        self.entries.push(Entry { count: 2, symbol });
        self.total += 2;
        if self.entries.len() - 1 == self.expected {
            self.total -= self.entries[0].count;
            self.entries[0].count = 0;
        }
        Some(symbol)
    }
}

struct Block {
    literals: [Model; 4],
    lengths: [Model; LENGTHS],
    low: Model,
    high: Model,
    middle: Vec<Option<Model>>,
    literal_count: u32,
    max_distance: u32,
    low_count: u32,
    middle_count: u32,
}

impl Block {
    fn new(header: &[u8]) -> Option<Self> {
        let mut words = header
            .chunks_exact(4)
            .map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]]));
        let sizes = words.next()?;
        let limits = words.next()?;
        let length_groups = words.next()?.to_be_bytes();
        let literal_count = sizes & 511;
        let max_distance = sizes >> 9;
        let low_count = (max_distance + 1).min(4);
        let middle_count = ((max_distance >> 2) + 1).min(256);
        let high_count = (max_distance >> 10) + 1;
        Some(Self {
            literals: std::array::from_fn(|_| {
                Model::new(literal_count.saturating_sub(1), limits & 511)
            }),
            lengths: std::array::from_fn(|length| {
                Model::new(64, u32::from(length_groups[(length / 16).min(3)]))
            }),
            low: Model::new(low_count - 1, low_count),
            high: Model::new(high_count - 1, (limits >> 19) + 1),
            middle: (0..high_count).map(|_| None).collect(),
            literal_count,
            max_distance,
            low_count,
            middle_count,
        })
    }

    fn decode(
        &mut self,
        stream: &mut Arithmetic<'_>,
        output: &mut Vec<u8>,
        stop: usize,
        size: usize,
    ) -> Option<()> {
        let start = output.len();
        let mut previous = 0;
        while output.len() < stop {
            let length = self.lengths[previous].decode(stream, LENGTHS as u32)? as usize;
            previous = length;
            if length == 0 {
                let byte = self.literals[output.len() & 3].decode(stream, self.literal_count)?;
                output.push(byte as u8);
                continue;
            }
            let len = match length {
                1..=60 => length + 1,
                61..=64 => [128, 192, 256, 512][length - 61],
                _ => return None,
            };
            let max = self.max_distance.min((output.len() - start) as u32);
            let low = self.low.decode(stream, self.low_count)?;
            let high = self.high.decode(stream, (max >> 10) + 1)?;
            let middle = self
                .middle
                .get_mut(high as usize)?
                .get_or_insert_with(|| Model::new(self.middle_count - 1, self.middle_count));
            let mid = middle.decode(stream, ((max >> 2) + 1).min(256))?;
            let distance = (1 + low + (mid << 2) + (high << 10)) as usize;
            if distance > output.len() || len > size - output.len() {
                return None;
            }
            for _ in 0..len {
                output.push(output[output.len() - distance]);
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn decodes_an_arithmetic_literal_in_the_selected_block() {
        let mut packed = vec![0; 36];
        packed[24..28].copy_from_slice(&256u32.to_le_bytes());
        packed[28..32].copy_from_slice(&256u32.to_le_bytes());
        // The initial all-escape length tree consumes no range. Its uniform
        // length symbol is zero, followed by one literal in the narrowed range.
        let literal_interval = (1u32 << 31) / 65 / 256;
        let code = literal_interval * u32::from(b'A');
        packed.extend((code * 2).to_be_bytes());
        assert_eq!(decompress(&packed, [0, 0, 1]).as_deref(), Some(&b"A"[..]));
        assert!(decompress(&packed[..36], [0, 0, 1]).is_none());
        assert!(decompress(&packed, [2, 0, 1]).is_none());
    }

    proptest! {
        #[test]
        fn arbitrary_sections_do_not_panic(
            packed in prop::collection::vec(any::<u8>(), 0..160),
            boundaries in prop::array::uniform3(0usize..512),
        ) {
            let mut stops = boundaries;
            stops.sort_unstable();
            if let Some(bytes) = decompress(&packed, stops) {
                prop_assert_eq!(bytes.len(), stops[2]);
            }
        }
    }
}
