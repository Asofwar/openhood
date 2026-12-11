//! The ponds of an installed world package.

use thiserror::Error;

/// Resource type of one world pond, read at group zero with one instance per pond.
pub const TYPE_ID: u32 = 0x707C_A200;

/// The leading fields of a pond resource.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldPond {
    pub version: u16,
    /// World height of the pond surface.
    pub water_level: f32,
    /// Inclusive world tile bounds in the order minimum X, minimum Z,
    /// maximum X, maximum Z.
    pub tiles: [i32; 4],
}

impl WorldPond {
    /// Whether a world X/Z lies within the tiles from which the pond builds
    /// its water area.
    pub fn bounds_contain(&self, [x, z]: [f32; 2]) -> bool {
        let [min_x, min_z, max_x, max_z] = self.tiles.map(|tile| tile as f32);
        (min_x..=max_x + 1.).contains(&x) && (min_z..=max_z + 1.).contains(&z)
    }
}

/// Failure to decode a pond resource.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum WorldPondError {
    #[error("truncated world pond resource")]
    Truncated,
}

/// Reads the version, the water level and the tile bounds that lead the
/// resource. TS3W Steam 1.67.2 reads them in this order (`0xB63340`).
pub fn parse(bytes: &[u8]) -> Result<WorldPond, WorldPondError> {
    let field = |offset: usize| -> Result<[u8; 4], WorldPondError> {
        bytes
            .get(offset..offset + 4)
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(WorldPondError::Truncated)
    };
    let version = bytes.get(..2).ok_or(WorldPondError::Truncated)?;
    Ok(WorldPond {
        version: u16::from_le_bytes([version[0], version[1]]),
        water_level: f32::from_le_bytes(field(2)?),
        tiles: [
            i32::from_le_bytes(field(6)?),
            i32::from_le_bytes(field(10)?),
            i32::from_le_bytes(field(14)?),
            i32::from_le_bytes(field(18)?),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_level_and_the_tile_bounds() {
        let mut bytes = 5_u16.to_le_bytes().to_vec();
        bytes.extend(72.5_f32.to_le_bytes());
        for tile in [1255_i32, 806, 1527, 1078] {
            bytes.extend(tile.to_le_bytes());
        }
        bytes.extend([0xAB; 8]);
        let pond = parse(&bytes).unwrap();
        assert_eq!(
            pond,
            WorldPond {
                version: 5,
                water_level: 72.5,
                tiles: [1255, 806, 1527, 1078],
            }
        );
        assert!(pond.bounds_contain([1255.0, 806.0]));
        assert!(pond.bounds_contain([1528.0, 1079.0]));
        assert!(!pond.bounds_contain([1185.3, 1071.9]));
        assert!(!pond.bounds_contain([1300.0, 1079.5]));
        assert_eq!(parse(&bytes[..21]), Err(WorldPondError::Truncated));
    }
}
