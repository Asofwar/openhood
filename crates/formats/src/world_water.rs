//! The water settings of an installed world package.

use thiserror::Error;

/// Resource type of the world's water settings, read at group zero,
/// instance one, like the heightmap.
pub const TYPE_ID: u32 = 0xB074_ACE6;

/// The leading fields of the water resource.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldWater {
    pub version: u16,
    /// World height of the sea surface.
    pub sea_level: f32,
}

/// Failure to decode the water resource.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum WorldWaterError {
    #[error("truncated world water resource")]
    Truncated,
}

/// Reads the version and the sea level that lead the resource. TS3W Steam
/// 1.67.2 reads them in this order before anything else (`0xC0BFB0`).
pub fn parse(bytes: &[u8]) -> Result<WorldWater, WorldWaterError> {
    let version = bytes.get(..2).ok_or(WorldWaterError::Truncated)?;
    let level = bytes.get(2..6).ok_or(WorldWaterError::Truncated)?;
    Ok(WorldWater {
        version: u16::from_le_bytes([version[0], version[1]]),
        sea_level: f32::from_le_bytes([level[0], level[1], level[2], level[3]]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_version_then_the_sea_level() {
        let mut bytes = 3_u16.to_le_bytes().to_vec();
        bytes.extend(10.25_f32.to_le_bytes());
        bytes.extend([0xAB; 8]);
        assert_eq!(
            parse(&bytes),
            Ok(WorldWater {
                version: 3,
                sea_level: 10.25,
            })
        );
        assert_eq!(parse(&bytes[..5]), Err(WorldWaterError::Truncated));
    }
}
