//! The PC stream codec operates on individual UTF-16 words. Converting
//! through a Rust String would merge surrogate pairs or discard isolated
//! words, and change both the length prefix and the result.

use super::{memory, with_cursor, EOF, INVALID_DATA, IO_ERROR, MAX_UTF8_BYTES};

fn encode(unit: u16, out: &mut [u8; 3]) -> usize {
    let tail = |value: u16| 0x80 | (value as u8 & 63);
    match unit {
        0..=0x7f => {
            out[0] = unit as u8;
            1
        }
        0x80..=0x7ff => {
            out[0] = 0xc0 | (unit >> 6) as u8;
            out[1] = tail(unit);
            2
        }
        _ => {
            *out = [0xe0 | (unit >> 12) as u8, tail(unit >> 6), tail(unit)];
            3
        }
    }
}

fn encoded(units: &[u16]) -> Result<Vec<u8>, i32> {
    let mut result = Vec::new();
    let length = units
        .iter()
        .map(|&u| 1 + usize::from(u >= 128) + usize::from(u >= 2048))
        .sum::<usize>();
    if length > i32::MAX as usize {
        return Err(IO_ERROR);
    }
    result.try_reserve_exact(length).map_err(|_| IO_ERROR)?;
    let mut bytes = [0; 3];
    for &u in units {
        let size = encode(u, &mut bytes);
        result.extend_from_slice(&bytes[..size]);
    }
    Ok(result)
}

fn prefix(mut length: usize) -> ([u8; 5], usize) {
    let mut result = [0; 5];
    let mut n = 0;
    loop {
        let low = (length & 127) as u8;
        length >>= 7;
        result[n] = low | if length == 0 { 0 } else { 128 };
        n += 1;
        if length == 0 {
            return (result, n);
        }
    }
}

pub(crate) fn write_text(id: u32, units: &[u16], sized: bool) -> i32 {
    if let Err(status) = super::size(id) {
        return status;
    }
    let bytes = match encoded(units) {
        Ok(data) => data,
        Err(status) => return status,
    };
    if sized {
        let (length, n) = prefix(bytes.len());
        let status = memory::write(id, &length[..n]);
        if status != 0 {
            return status;
        }
    }
    memory::write(id, &bytes)
}

pub(crate) fn write_one(id: u32, unit: u16) -> i32 {
    let mut bytes = [0; 3];
    // This entry uses the terminating-string helper with an explicit
    // length of one. It discounts one byte even without a terminator.
    let count = encode(unit, &mut bytes) - 1;
    memory::write(id, &bytes[..count])
}

fn extra(first: u8) -> usize {
    match first {
        0xc2..=0xdf => 1,
        0xe0..=0xef => 2,
        0xf0..=0xf4 => 3,
        _ => 0,
    }
}

fn decode_unit(bytes: &[u8]) -> Option<(u16, usize)> {
    let first = *bytes.first()?;
    let width = match first {
        0..=127 => return Some((u16::from(first), 1)),
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => return None,
    };
    let rest = bytes.get(1..width)?;
    if first == 0xe0 && rest[0] < 0xa0 || first == 0xf0 && rest[0] < 0x90 {
        return None;
    }
    let mut unit = u16::from(first & (0x7f >> width));
    for &byte in rest {
        if byte & 0xc0 != 0x80 {
            return None;
        }
        // Four-byte input is reduced to a single 16-bit word by this converter.
        unit = (unit << 6) | u16::from(byte & 63);
    }
    Some((unit, width))
}

fn decode(mut bytes: &[u8], out: &mut [u16]) -> Result<usize, i32> {
    let mut n = 0;
    while !bytes.is_empty() {
        let (unit, width) = decode_unit(bytes).ok_or(INVALID_DATA)?;
        *out.get_mut(n).ok_or(INVALID_DATA)? = unit;
        bytes = &bytes[width..];
        n += 1;
    }
    Ok(n)
}

pub(crate) fn read_text(id: u32) -> Result<Option<Vec<u16>>, i32> {
    with_cursor(id, |cursor| {
        let start = cursor.position() as usize;
        let mut at = start;
        let mut shift = 0u32;
        let mut length = 0u32;
        loop {
            let Some(&b) = cursor.get_ref().get(at) else {
                cursor.set_position(at as u64);
                return Ok(None);
            };
            length = length.wrapping_add(u32::from(b & 127).wrapping_shl(shift));
            shift = shift.wrapping_add(7);
            at += 1;
            if b < 128 {
                break;
            }
        }
        let length = length as usize;
        cursor.set_position(at as u64);
        if length > MAX_UTF8_BYTES {
            return Err(INVALID_DATA);
        }
        let end = (at + length).min(cursor.get_ref().len());
        cursor.set_position(end as u64);
        if end - at != length {
            return Err(EOF);
        }
        let mut result = vec![0; length];
        let count = decode(&cursor.get_ref()[at..end], &mut result)?;
        result.truncate(count);
        Ok(Some(result))
    })
}

/// The scalar entry checks for exactly one byte in its second read and
/// supplies the continuation count as the converter's input length.
pub(crate) fn read_one(id: u32) -> Result<u16, i32> {
    let mut bytes = [0; 4];
    if memory::read(id, &mut bytes[..1])? != 1 {
        return Err(EOF);
    }
    if bytes[0] < 128 {
        return Ok(u16::from(bytes[0]));
    }
    let n = extra(bytes[0]);
    if n == 0 {
        return Err(INVALID_DATA);
    }
    if memory::read(id, &mut bytes[1..=n])? != 1 {
        return Err(EOF);
    }
    decode_unit(&bytes[..n]).map(|(u, _)| u).ok_or(INVALID_DATA)
}

/// Fetch at least one byte for every requested word, then read additional
/// bytes only for leading bytes in the last complete batch.
pub(crate) fn read_chars(id: u32, out: &mut [u16]) -> Result<usize, i32> {
    with_cursor(id, |cursor| {
        let start = cursor.position() as usize;
        let data = cursor.get_ref().get(start..).unwrap_or_default();
        let mut request = out.len();
        let mut used = 0;
        while request != 0 {
            let n = (data.len() - used).min(request);
            let chunk = &data[used..used + n];
            used += n;
            if n < request {
                break;
            }
            request = chunk.iter().map(|&byte| extra(byte)).sum();
        }
        let result = decode(&data[..used], out);
        cursor.set_position((start + used) as u64);
        result
    })
}

#[cfg(test)]
mod tests;
