use thiserror::Error;

const MAX_OUTPUT_SIZE: usize = 256 * 1024 * 1024;
const MAX_LITERAL_RUN: usize = 112;
const MAX_MATCH: usize = 1028;

/// Failure to decode or encode a DBPF RefPack stream.
#[derive(Debug, Error)]
pub enum RefPackError {
    /// Unrecognized DBPF RefPack signature or flags.
    #[error("invalid RefPack header")]
    InvalidHeader,
    /// A header, command, literal, or end marker was cut short.
    #[error("truncated RefPack stream")]
    Truncated,
    /// The uncompressed size exceeds the supported limit.
    #[error("RefPack output size {size} exceeds limit {MAX_OUTPUT_SIZE}")]
    SizeLimit {
        /// Uncompressed size in bytes.
        size: usize,
    },
    /// A command would exceed the size in the stream header.
    #[error("RefPack command exceeds the declared output size of {size} bytes")]
    OutputOverflow {
        /// Declared uncompressed size.
        size: usize,
    },
    /// A match refers to bytes before the start of the output.
    #[error("RefPack distance {distance} exceeds the {produced} bytes of history")]
    InvalidDistance {
        /// Requested match distance in bytes.
        distance: usize,
        /// Number of bytes already decoded.
        produced: usize,
    },
    /// The stream ended before it produced the declared size.
    #[error("RefPack declared {expected} bytes but produced {actual}")]
    SizeMismatch {
        /// Uncompressed size declared by the header.
        expected: usize,
        /// Number of bytes actually decoded.
        actual: usize,
    },
    /// The codec could not allocate its output buffer.
    #[error("cannot allocate RefPack buffer")]
    Allocation(#[from] std::collections::TryReserveError),
}

/// Decodes a DBPF RefPack block of up to 256 MiB in one output allocation.
///
/// Bytes after the end command are outside the decoded stream.
pub fn decompress(mut input: &[u8]) -> Result<Vec<u8>, RefPackError> {
    let [flags, signature] = read_array(&mut input)?;
    if signature != 0xfb || flags & 0x3f != 0x10 {
        return Err(RefPackError::InvalidHeader);
    }
    let size = if flags & 0x80 == 0 {
        let [a, b, c] = read_array(&mut input)?;
        u32::from_be_bytes([0, a, b, c])
    } else {
        u32::from_be_bytes(read_array(&mut input)?)
    } as usize;
    check_size_limit(size)?;

    let mut output = Vec::new();
    output.try_reserve_exact(size)?;
    loop {
        let [control] = read_array(&mut input)?;
        let control = usize::from(control);
        let (literals, length, distance) = match control {
            0x00..=0x7f => {
                let [a] = read_array(&mut input)?;
                (
                    control & 3,
                    ((control >> 2) & 7) + 3,
                    ((control & 0x60) << 3) + usize::from(a) + 1,
                )
            }
            0x80..=0xbf => {
                let [a, b] = read_array(&mut input)?;
                (
                    usize::from(a >> 6),
                    (control & 0x3f) + 4,
                    usize::from(u16::from_be_bytes([a & 0x3f, b])) + 1,
                )
            }
            0xc0..=0xdf => {
                let [a, b, c] = read_array(&mut input)?;
                (
                    control & 3,
                    ((control & 0x0c) << 6) + usize::from(c) + 5,
                    ((control & 0x10) << 12) + usize::from(u16::from_be_bytes([a, b])) + 1,
                )
            }
            0xe0..=0xfb => ((control - 0xdf) * 4, 0, 0),
            _ => (control & 3, 0, 0),
        };
        if literals + length > size - output.len() {
            return Err(RefPackError::OutputOverflow { size });
        }
        let (plain, rest) = input
            .split_at_checked(literals)
            .ok_or(RefPackError::Truncated)?;
        input = rest;
        output.extend_from_slice(plain);

        if length != 0 {
            let produced = output.len();
            let start = produced
                .checked_sub(distance)
                .ok_or(RefPackError::InvalidDistance { distance, produced })?;
            if distance == 1 {
                output.resize(produced + length, output[start]);
            } else {
                let mut remaining = length;
                // Every appended copy extends the available prefix of the repeating pattern.
                while remaining != 0 {
                    let count = remaining.min(output.len() - start);
                    output.extend_from_within(start..start + count);
                    remaining -= count;
                }
            }
        }
        if control >= 0xfc {
            if output.len() != size {
                return Err(RefPackError::SizeMismatch {
                    expected: size,
                    actual: output.len(),
                });
            }
            return Ok(output);
        }
    }
}

/// Encodes a DBPF RefPack block using literal runs and matches of repeated bytes.
///
/// This encoder favors simplicity over compression ratio and accepts up to 256 MiB.
pub fn compress(input: &[u8]) -> Result<Vec<u8>, RefPackError> {
    check_size_limit(input.len())?;
    let size = (input.len() as u32).to_be_bytes();
    let mut output = Vec::new();
    // A match replaces at least five bytes with a four-byte command. Each
    // separate literal command has at least four bytes to pay for its opcode.
    output.try_reserve_exact(input.len() + input.len() / MAX_LITERAL_RUN + 7)?;
    if size[0] == 0 {
        output.extend_from_slice(&[0x10, 0xfb, size[1], size[2], size[3]]);
    } else {
        output.extend_from_slice(&[0x90, 0xfb]);
        output.extend_from_slice(&size);
    }

    let mut literal_start = 0;
    let mut position = 0;
    while position < input.len() {
        if position > 0 && input[position] == input[position - 1] {
            let byte = input[position];
            let length = input[position..]
                .iter()
                .take(MAX_MATCH)
                .take_while(|&&b| b == byte)
                .count();
            if length >= 5 {
                let pending = position - literal_start;
                let bulk = pending & !3;
                if bulk != 0 {
                    write_literals(&mut output, &input[literal_start..literal_start + bulk]);
                }
                let literals = pending - bulk;
                let match_size = length - 5;
                output.extend_from_slice(&[
                    0xc0 | (((match_size >> 8) as u8) << 2) | literals as u8,
                    0,
                    0,
                    match_size as u8,
                ]);
                output.extend_from_slice(&input[position - literals..position]);
                position += length;
                literal_start = position;
                continue;
            }
        }
        position += 1;
        if position - literal_start == MAX_LITERAL_RUN {
            write_literals(&mut output, &input[literal_start..position]);
            literal_start = position;
        }
    }

    let bulk_end = position - ((position - literal_start) & 3);
    if bulk_end != literal_start {
        write_literals(&mut output, &input[literal_start..bulk_end]);
    }
    output.push(0xfc | (position - bulk_end) as u8);
    output.extend_from_slice(&input[bulk_end..]);
    Ok(output)
}

fn write_literals(output: &mut Vec<u8>, literals: &[u8]) {
    output.push(0xdf + (literals.len() / 4) as u8);
    output.extend_from_slice(literals);
}

fn check_size_limit(size: usize) -> Result<(), RefPackError> {
    if size > MAX_OUTPUT_SIZE {
        Err(RefPackError::SizeLimit { size })
    } else {
        Ok(())
    }
}

fn read_array<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], RefPackError> {
    let (array, rest) = input.split_first_chunk().ok_or(RefPackError::Truncated)?;
    *input = rest;
    Ok(*array)
}
