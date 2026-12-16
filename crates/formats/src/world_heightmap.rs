//! Sampled terrain elevations from an installed world package.

use thiserror::Error;

/// Resource type of the installed world's terrain heightmap.
pub const TYPE_ID: u32 = 0x2AD1_95F2;
/// Instance of the primary heightmap resource in group zero.
pub const INSTANCE_ID: u64 = 1;

const HEADER_SIZE: usize = 20;

/// World-space ground heights on an X-major grid starting at the world origin.
#[derive(Debug)]
pub struct WorldHeightmap {
    dimensions: [usize; 2],
    height_scale: f32,
    spacing: f32,
    samples: Vec<u16>,
    expanded: Option<Vec<f32>>,
    keep_loaded: bool,
}

/// Failure to decode the supported world heightmap format.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum WorldHeightmapError {
    #[error("unsupported world heightmap header")]
    Header,
    #[error("invalid world heightmap scale or spacing")]
    Scale,
    #[error("world heightmap dimensions do not match its sample data")]
    Dimensions,
}

impl WorldHeightmap {
    /// Decodes the grid of little-endian 16-bit elevation samples.
    pub fn parse(bytes: &[u8]) -> Result<Self, WorldHeightmapError> {
        let (header, payload) = bytes
            .split_at_checked(HEADER_SIZE)
            .ok_or(WorldHeightmapError::Header)?;
        let [width, depth, height_scale, spacing, layout] = std::array::from_fn(|index| {
            let offset = index * 4;
            u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap())
        });
        if layout != 1 {
            return Err(WorldHeightmapError::Header);
        }
        let height_scale = f32::from_bits(height_scale);
        let spacing = f32::from_bits(spacing);
        if height_scale <= 0.0
            || !(f32::from(u16::MAX) * height_scale).is_finite()
            || spacing <= 0.0
            || !spacing.is_finite()
        {
            return Err(WorldHeightmapError::Scale);
        }
        let dimensions = [width as usize, depth as usize];
        let expected_bytes = dimensions[0]
            .checked_mul(dimensions[1])
            .and_then(|count| count.checked_mul(2));
        if width < 2 || depth < 2 || expected_bytes != Some(payload.len()) {
            return Err(WorldHeightmapError::Dimensions);
        }

        let samples = payload
            .chunks_exact(2)
            .map(|sample| u16::from_le_bytes([sample[0], sample[1]]))
            .collect();
        Ok(Self {
            dimensions,
            height_scale,
            spacing,
            samples,
            expanded: None,
            keep_loaded: false,
        })
    }

    /// Prepare height samples for repeated ground and routing queries. Keep
    /// the scale outside interpolation so both representations round alike.
    pub fn load_related(&mut self, keep_loaded: bool) {
        if self.expanded.is_none() {
            self.expanded = Some(self.samples.iter().copied().map(f32::from).collect());
        }
        self.keep_loaded |= keep_loaded;
    }

    /// A retained grid survives ordinary releases, even after a nested load.
    pub fn unload_related(&mut self, force: bool) {
        if force || !self.keep_loaded {
            self.keep_loaded = false;
            self.expanded = None;
        }
    }

    fn sample(&self, index: usize) -> f32 {
        match &self.expanded {
            Some(values) => values[index],
            None => f32::from(self.samples[index]),
        }
    }

    /// Number of stored sample columns and rows, including the final boundary.
    pub fn dimensions(&self) -> [usize; 2] {
        self.dimensions
    }

    /// World-space distance between adjacent samples in either horizontal axis.
    pub fn spacing(&self) -> f32 {
        self.spacing
    }

    /// Height on the terrain triangle used to build the water routing grid.
    /// Both far edges lack a complete tile and return `None`.
    pub fn routing_height(&self, x: f32, z: f32) -> Option<f32> {
        let inverse_step = self.spacing.recip();
        let locate = |coordinate: f32, count: usize| {
            let tile = (f64::from(coordinate) * f64::from(inverse_step)).floor();
            (tile >= 0.0 && tile < (count - 1) as f64)
                .then_some((tile as usize, coordinate - tile as f32 * self.spacing))
        };
        let [width, depth] = self.dimensions;
        let (column, dx) = locate(x, width)?;
        let (row, dz) = locate(z, depth)?;
        let i = row * width + column;
        let sample = |offset| self.sample(i + offset);
        let near = sample(0);
        let far = sample(width + 1);
        let (rise_x, rise_z) = if dz >= dx {
            let left = sample(width);
            (far - left, left - near)
        } else {
            let right = sample(1);
            (right - near, far - right)
        };
        let rise = rise_x * self.height_scale * dx + rise_z * self.height_scale * dz;
        Some(near * self.height_scale + rise * inverse_step)
    }

    /// Interpolates ground Y from the stored elevations. Returns `None` outside the grid.
    pub fn sample_height(&self, x: f32, z: f32) -> Option<f32> {
        let x = f64::from(x) / f64::from(self.spacing);
        let z = f64::from(z) / f64::from(self.spacing);
        let [width, depth] = self.dimensions;
        if !(0.0..=(width - 1) as f64).contains(&x) || !(0.0..=(depth - 1) as f64).contains(&z) {
            return None;
        }

        let column = x as usize;
        let row = z as usize;
        let next_column = (column + 1).min(width - 1);
        let next_row = (row + 1).min(depth - 1);
        let horizontal = (x - column as f64) as f32;
        let vertical = (z - row as f64) as f32;
        let sample = |column, row| self.sample(row * width + column);
        let interpolate = |a, b, fraction| a + (b - a) * fraction;
        let top = interpolate(sample(column, row), sample(next_column, row), horizontal);
        let bottom = interpolate(
            sample(column, next_row),
            sample(next_column, next_row),
            horizontal,
        );
        Some(interpolate(top, bottom, vertical) * self.height_scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        let mut bytes = Vec::new();
        for word in [2, 3, 0.25_f32.to_bits(), 0.5_f32.to_bits(), 1] {
            bytes.extend(word.to_le_bytes());
        }
        for sample in [0_u16, 4, 12, 24, 40, 48] {
            bytes.extend(sample.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn pinned_samples_survive_a_nested_load_until_forced_release() {
        let mut map = WorldHeightmap::parse(&fixture()).unwrap();
        let read = |m: &WorldHeightmap| (m.routing_height(0.2, 0.3), m.sample_height(0.1, 0.6));
        let expected = read(&map);
        map.load_related(true);
        map.load_related(false);
        map.unload_related(false);
        assert!(map.expanded.is_some());
        assert_eq!(read(&map), expected);
        map.unload_related(true);
        assert!(map.expanded.is_none());
        map.load_related(false);
        map.unload_related(false);
        assert!(map.expanded.is_none());
        assert_eq!(read(&map), expected);
    }

    #[test]
    fn samples_scaled_x_major_heights_in_world_coordinates() {
        let terrain = WorldHeightmap::parse(&fixture()).unwrap();
        assert_eq!(terrain.dimensions(), [2, 3]);
        assert_eq!(terrain.sample_height(0.5, 0.0), Some(1.0));
        assert_eq!(terrain.sample_height(0.0, 0.5), Some(3.0));
        assert_eq!(terrain.sample_height(0.25, 0.25), Some(2.5));
        assert_eq!(terrain.sample_height(0.5, 1.0), Some(12.0));
        assert_eq!(terrain.sample_height(0.25, 1.0), Some(11.0));
        assert_eq!(terrain.sample_height(-0.01, 0.0), None);
        assert_eq!(terrain.sample_height(0.0, 1.01), None);
        assert_eq!(terrain.sample_height(f32::NAN, 0.0), None);
    }

    #[test]
    fn routing_uses_the_triangle_on_each_side_of_the_rising_diagonal() {
        let terrain = WorldHeightmap::parse(&fixture()).unwrap();
        // The first tile has heights (0, 1) and (3, 6) with a half-metre step.
        assert_eq!(terrain.routing_height(0.25, 0.25), Some(3.0));
        assert_eq!(terrain.routing_height(0.375, 0.125), Some(2.0));
        assert_eq!(terrain.routing_height(0.125, 0.375), Some(3.0));
        assert_eq!(terrain.routing_height(0.0, 0.5), Some(3.0));
        assert_eq!(terrain.routing_height(0.0, 0.0), Some(0.0));
        for (x, z) in [
            (0.5, 0.0),
            (0.0, 1.0),
            (-0.01, 0.0),
            (f32::NAN, 0.25),
            (0.25, f32::INFINITY),
        ] {
            assert_eq!(terrain.routing_height(x, z), None);
        }
    }

    #[test]
    fn rejects_malformed_headers_and_sample_lengths() {
        let mut bytes = fixture();
        assert!(matches!(
            WorldHeightmap::parse(&bytes[..bytes.len() - 1]),
            Err(WorldHeightmapError::Dimensions)
        ));
        bytes[12..16].copy_from_slice(&0_f32.to_le_bytes());
        assert!(matches!(
            WorldHeightmap::parse(&bytes),
            Err(WorldHeightmapError::Scale)
        ));
        bytes[16..20].copy_from_slice(&2_u32.to_le_bytes());
        assert!(matches!(
            WorldHeightmap::parse(&bytes),
            Err(WorldHeightmapError::Header)
        ));
    }
}
