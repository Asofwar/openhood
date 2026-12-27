//! The environment map of a sky state: the colors of a world by the hour.
//!
//! 64 rows of 128 BGRA pixels behind a DDS header. A row holds one color of
//! the sky every 0.2 hours from midnight.

/// Texture type and group of the maps in a world, named `WorldEnvt_<state>`.
pub const TYPE: u32 = 0x00B2_D882;
pub const GROUP: u32 = 0x0076_A684;

const HEADER: usize = 128;
const COLUMNS: usize = 128;
const BYTES: usize = HEADER + 64 * COLUMNS * 4;
/// One color every 0.2 hours of the day.
const HOURS: usize = 120;
/// The brightest color of a map.
const SCALE: f32 = 1.5;

/// The rows that OpenHood reads.
#[derive(Clone, Copy, Debug)]
pub enum Row {
    /// The light of the sun and the moon on the world.
    SunMoonLight = 0,
    AmbientSkyTop = 2,
    AmbientSkyBottom = 4,
    Water = 7,
    /// The reflection of the sun and the moon in the water.
    SunMoonReflection = 9,
    /// The disc of the sun and the halo round it.
    Sun = 12,
    Halo = 14,
    SkyLight = 17,
    HorizonLight = 19,
    SkyDark = 21,
    HorizonDark = 23,
}

/// A checked environment map.
#[derive(Clone, Copy, Debug)]
pub struct EnvironmentMap<'a>(&'a [u8]);

impl<'a> EnvironmentMap<'a> {
    /// `None` when the bytes are not a map of the known layout.
    pub fn parse(bytes: &'a [u8]) -> Option<Self> {
        let word = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let expected = [
            (0, 0x2053_4444),
            (12, 64),
            (16, 128),
            (84, 0),
            (88, 32),
            (92, 0x00FF_0000),
            (96, 0x0000_FF00),
            (100, 0x0000_00FF),
        ];
        let known =
            bytes.len() >= BYTES && expected.iter().all(|&(at, value)| word(at) == Some(value));
        known.then_some(Self(bytes))
    }

    /// The normalized RGB of a row at noon, up to 1.5.
    pub fn noon(self, row: Row) -> [f32; 3] {
        self.color(row as usize, HOURS / 2)
    }

    /// The hours of the day with the normalized RGB of a row, up to 1.5.
    pub fn day(self, row: Row) -> impl Iterator<Item = (f32, [f32; 3])> + 'a {
        self.hours(row as usize)
    }

    /// The day of a tint of the lower (0) or the upper (1) cloud layer: away
    /// from the sun and towards it, the same two at the horizon, the shadow.
    pub fn cloud_day(
        self,
        layer: usize,
        tint: usize,
    ) -> impl Iterator<Item = (f32, [f32; 3])> + 'a {
        debug_assert!(layer < 2 && tint < 5);
        self.hours(27 + 11 * layer + 2 * tint)
    }

    fn hours(self, row: usize) -> impl Iterator<Item = (f32, [f32; 3])> + 'a {
        (0..HOURS).map(move |column| (column as f32 / 5., self.color(row, column)))
    }

    fn color(self, row: usize, column: usize) -> [f32; 3] {
        let at = HEADER + (row * COLUMNS + column) * 4;
        [2, 1, 0].map(|channel| f32::from(self.0[at + channel]) / 255. * SCALE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_gives_its_color_at_noon() {
        let mut bytes = vec![0; BYTES];
        for (at, value) in [
            (0, 0x2053_4444_u32),
            (12, 64),
            (16, 128),
            (88, 32),
            (92, 0x00FF_0000),
            (96, 0x0000_FF00),
            (100, 0x0000_00FF),
        ] {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let noon = 128 + (7 * 128 + 60) * 4;
        bytes[noon..noon + 3].copy_from_slice(&[255, 0, 51]);
        let map = EnvironmentMap::parse(&bytes).unwrap();
        let [red, green, blue] = map.noon(Row::Water);
        assert!((red - 0.3).abs() < 1e-6 && green == 0. && blue == 1.5);
        assert_eq!(map.noon(Row::HorizonDark), [0.; 3]);
        let day: Vec<_> = map.day(Row::Water).collect();
        assert_eq!(day.len(), 120);
        assert_eq!(day[60], (12., map.noon(Row::Water)));
        assert_eq!(day[119], (23.8, [0.; 3]));
        // The upper clouds start five rows and a gap after the lower ones.
        for (row, blue) in [(27, 51), (35, 102), (38, 153), (46, 204)] {
            bytes[128 + row * 512 + 240] = blue;
        }
        let map = EnvironmentMap::parse(&bytes).unwrap();
        let noon = |layer, tint| map.cloud_day(layer, tint).nth(60).unwrap().1[2];
        for (layer, tint, blue) in [(0, 0, 0.3), (0, 4, 0.6), (1, 0, 0.9), (1, 4, 1.2)] {
            assert!((noon(layer, tint) - blue).abs() < 1e-6, "{layer} {tint}");
        }
        assert!(EnvironmentMap::parse(&bytes[..BYTES - 1]).is_none());
        bytes[88] = 24;
        assert!(EnvironmentMap::parse(&bytes).is_none());
    }
}
