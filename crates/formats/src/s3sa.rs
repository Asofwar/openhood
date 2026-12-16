const BLOCK_SIZE: usize = 512;

/// A malformed S3SA resource or an invalid managed image.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("truncated {0}")]
    Truncated(&'static str),
    #[error("invalid {0}")]
    Invalid(&'static str),
}

/// The name in the CLI Module table and the metadata root's version string.
#[derive(Debug, PartialEq, Eq)]
pub struct Metadata {
    pub module_name: String,
    pub version: String,
}

/// Header fields, block descriptors and the decoded managed image.
#[derive(Debug)]
pub struct ScriptAssembly {
    pub version: u8,
    pub game_version: Option<String>,
    pub reserved: u32,
    /// Opaque 64-byte header field, preserved without interpreting signatures.
    pub checksum: [u8; 64],
    pub blocks: Vec<u64>,
    /// The image includes padding up to the last logical block.
    pub image: Vec<u8>,
    pub metadata: Metadata,
}

/// The mod list is populated when the directory has been read, before PE decoding.
pub fn has_mod_directory(bytes: &[u8]) -> bool {
    matches!(directory(bytes), Ok(Directory { version: 1 | 2, .. }))
}

struct Directory<'a> {
    version: u8,
    game_version: Option<String>,
    reserved: u32,
    checksum: [u8; 64],
    table: &'a [u8],
    payload: &'a [u8],
}

fn directory(mut data: &[u8]) -> Result<Directory<'_>, Error> {
    let [version] = *take::<1>(&mut data, "S3SA version")?;
    let game_version = if version > 1 {
        let units = u32::from_le_bytes(*take::<4>(&mut data, "game version length")?) as usize;
        let len = units
            .checked_mul(2)
            .ok_or(Error::Invalid("game version length"))?;
        let (text, rest) = data
            .split_at_checked(len)
            .ok_or(Error::Truncated("game version"))?;
        data = rest;
        let units = text
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
        Some(
            char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .map_err(|_| Error::Invalid("game version encoding"))?,
        )
    } else {
        None
    };
    let reserved = u32::from_le_bytes(*take::<4>(&mut data, "S3SA reserved word")?);
    let checksum = *take::<64>(&mut data, "S3SA checksum field")?;
    let count = usize::from(u16::from_le_bytes(*take::<2>(
        &mut data,
        "S3SA block count",
    )?));
    if count == 0 {
        return Err(Error::Invalid("S3SA empty block table"));
    }
    let (table, payload) = data
        .split_at_checked(count * 8)
        .ok_or(Error::Truncated("S3SA block table"))?;
    Ok(Directory {
        version,
        game_version,
        reserved,
        checksum,
        table,
        payload,
    })
}

/// Decodes an S3SA block stream and validates the managed PE headers and Module name.
pub fn parse(data: &[u8]) -> Result<ScriptAssembly, Error> {
    let Directory {
        version,
        game_version,
        reserved,
        checksum,
        table,
        payload,
    } = directory(data)?;
    let count = table.len() / 8;
    let mut descriptors = table;
    let blocks = (0..count)
        .map(|_| {
            take::<8>(&mut descriptors, "S3SA block descriptor")
                .copied()
                .map(u64::from_le_bytes)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let expected = blocks
        .iter()
        .filter(|&&descriptor| descriptor & 1 == 0)
        .count()
        * BLOCK_SIZE;
    if payload.len() < expected {
        return Err(Error::Truncated("S3SA block data"));
    }
    if payload.len() != expected {
        return Err(Error::Invalid("S3SA block data size"));
    }
    let image = decode(table, &blocks, payload);
    let metadata = crate::clr::read_module(&image)?;
    Ok(ScriptAssembly {
        version,
        game_version,
        reserved,
        checksum,
        blocks,
        image,
        metadata,
    })
}

fn take<'a, const N: usize>(
    data: &mut &'a [u8],
    field: &'static str,
) -> Result<&'a [u8; N], Error> {
    let (value, rest) = data.split_first_chunk().ok_or(Error::Truncated(field))?;
    *data = rest;
    Ok(value)
}

fn decode(table: &[u8], blocks: &[u64], payload: &[u8]) -> Vec<u8> {
    let sum = blocks.iter().copied().fold(0u64, u64::wrapping_add);
    let mut state = sum as usize & (table.len() - 1);
    let mut image = vec![0; blocks.len() * BLOCK_SIZE];
    let present = image
        .chunks_exact_mut(BLOCK_SIZE)
        .zip(blocks)
        .filter_map(|(output, descriptor)| (descriptor & 1 == 0).then_some(output));
    for (output, input) in present.zip(payload.chunks_exact(BLOCK_SIZE)) {
        for (clear, &encoded) in output.iter_mut().zip(input) {
            *clear = encoded ^ table[state];
            state = (state + usize::from(encoded)) % table.len();
        }
    }
    image
}
