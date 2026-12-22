//! World routing and camera restriction map (WBND).

use thiserror::Error;

/// Package resource type of the world boundaries.
pub const TYPE_ID: u32 = 0x05DA_8AF6;
const BLOCK_SIDE: usize = 16;
const BLOCK_AREA: usize = BLOCK_SIDE * BLOCK_SIDE;

/// A map indexed by column and row in the stored tile order.
#[derive(Debug)]
pub struct WorldBounds {
    dimensions: [usize; 2],
    cells: Vec<u8>,
}

impl WorldBounds {
    /// The map of a world that stores none. It restricts nothing: the game
    /// leaves out a map without a restriction.
    pub fn open(dimensions: [usize; 2]) -> Self {
        Self {
            dimensions,
            cells: vec![0; dimensions[0] * dimensions[1]],
        }
    }

    /// Dimensions of the addressable restriction map in cells.
    pub fn dimensions(&self) -> [usize; 2] {
        self.dimensions
    }

    /// The stored value of a cell, zero for an implicit tile; `None` outside the map.
    pub fn value(&self, [column, row]: [usize; 2]) -> Option<u8> {
        (column < self.dimensions[0] && row < self.dimensions[1])
            .then(|| self.cells[row * self.dimensions[0] + column])
    }

    /// Whether the cell permits pedestrian routing, including implicit zero tiles.
    pub fn allows_walk(&self, [column, row]: [usize; 2]) -> bool {
        column < self.dimensions[0]
            && row < self.dimensions[1]
            && self.cells[row * self.dimensions[0] + column] == 0
    }
}

/// Failure to decode the supported WBND layout.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum Error {
    #[error("unsupported world boundaries header")]
    Header,
    #[error("invalid world boundaries dimensions")]
    Dimensions,
    #[error("invalid world boundaries layer")]
    Layer,
    #[error("invalid or duplicate world boundaries tile")]
    Tile,
}

/// Reads a one-layer version 0x300 mask with 16 by 16 tiles.
pub fn parse(bytes: &[u8]) -> Result<WorldBounds, Error> {
    if bytes.get(..4) != Some(&[0, 3, 0xff, 0xa5])
        || word(bytes, 12) != Some(BLOCK_SIDE)
        || word(bytes, 16) != Some(BLOCK_SIDE)
        || word(bytes, 20) != Some(1)
    {
        return Err(Error::Header);
    }
    let width = word(bytes, 4)
        .filter(|value| *value != 0)
        .ok_or(Error::Dimensions)?;
    let height = word(bytes, 8)
        .filter(|value| *value != 0)
        .ok_or(Error::Dimensions)?;
    if width % BLOCK_SIDE != 0 || height % BLOCK_SIDE != 0 {
        return Err(Error::Dimensions);
    }
    let columns = width / BLOCK_SIDE;
    let block_count = columns
        .checked_mul(height / BLOCK_SIDE)
        .filter(|count| *count <= usize::from(u16::MAX) + 1)
        .ok_or(Error::Dimensions)?;

    let layer_size = word(bytes, 24).ok_or(Error::Layer)?;
    let count = word(bytes, 28)
        .filter(|count| *count <= block_count)
        .ok_or(Error::Layer)?;
    let end = 28usize.checked_add(layer_size).ok_or(Error::Layer)?;
    let padding = bytes.get(end..).ok_or(Error::Layer)?;
    if bytes.get(32) != Some(&0) || padding.len() > 3 || padding.iter().any(|&value| value != 0) {
        return Err(Error::Layer);
    }
    let mut input = bytes.get(33..end).ok_or(Error::Layer)?;
    let mut blocks = vec![false; block_count];
    let mut cells = vec![0; width * height];
    for _ in 0..count {
        let &[first, second, packed] = input.first_chunk::<3>().ok_or(Error::Tile)?;
        input = &input[3..];
        let number = usize::from(u16::from_be_bytes([first, second]));
        let emitted = blocks.get_mut(number).ok_or(Error::Tile)?;
        if std::mem::replace(emitted, true) {
            return Err(Error::Tile);
        }
        let size = match packed {
            0 => BLOCK_AREA,
            1 => 1,
            _ => return Err(Error::Tile),
        };
        let (data, rest) = input.split_at_checked(size).ok_or(Error::Tile)?;
        input = rest;
        if data.iter().any(|value| !matches!(value, 0 | 0x80 | 0xff)) {
            return Err(Error::Tile);
        }
        let column = number % columns * BLOCK_SIDE;
        let row = number / columns * BLOCK_SIDE;
        for within_row in 0..BLOCK_SIDE {
            let start = (row + within_row) * width + column;
            let destination = &mut cells[start..start + BLOCK_SIDE];
            if packed == 1 {
                destination.fill(data[0]);
            } else {
                let offset = within_row * BLOCK_SIDE;
                destination.copy_from_slice(&data[offset..offset + BLOCK_SIDE]);
            }
        }
    }
    if !input.is_empty() {
        return Err(Error::Layer);
    }
    Ok(WorldBounds {
        dimensions: [width, height],
        cells,
    })
}

fn word(bytes: &[u8], offset: usize) -> Option<usize> {
    let bytes = bytes.get(offset..)?.first_chunk::<4>()?;
    usize::try_from(u32::from_le_bytes(*bytes)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        let mut bytes = vec![0, 3, 0xff, 0xa5];
        for value in [32u32, 32, 16, 16, 1, 4 + 1 + 4 + 259, 2] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend([0, 0, 1, 1, 0]);
        bytes.extend([0, 2, 0]);
        bytes.extend([0x80; BLOCK_AREA]);
        bytes[33 + 4 + 3] = 0;
        bytes
    }

    #[test]
    fn uses_tile_order_and_treats_omitted_tiles_as_zero() {
        let bounds = parse(&fixture()).unwrap();
        assert_eq!(bounds.dimensions(), [32, 32]);
        assert!(bounds.allows_walk([16, 15]));
        assert!(bounds.allows_walk([0, 16]));
        assert!(!bounds.allows_walk([1, 16]));
        assert!(bounds.allows_walk([15, 15]));
        assert!(!bounds.allows_walk([32, 0]));
        assert_eq!(bounds.value([1, 16]), Some(0x80));
        assert_eq!(bounds.value([0, 16]), Some(0));
        assert_eq!(bounds.value([32, 0]), None);
    }

    #[test]
    fn a_world_without_a_map_is_open_everywhere() {
        let bounds = WorldBounds::open([32, 16]);
        assert_eq!(bounds.dimensions(), [32, 16]);
        assert!(bounds.allows_walk([31, 15]));
        assert_eq!(bounds.value([31, 15]), Some(0));
        assert_eq!(bounds.value([31, 16]), None);
    }

    #[test]
    fn rejects_truncation_and_duplicate_tiles() {
        let mut bytes = fixture();
        assert!(parse(&bytes[..bytes.len() - 1]).is_err());
        bytes[38] = 1;
        assert!(matches!(parse(&bytes), Err(Error::Tile)));
    }
}
