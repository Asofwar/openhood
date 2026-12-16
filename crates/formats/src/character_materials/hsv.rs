const SIZE: usize = 16;

/// A sampled color lookup volume for an authored HSV shift.
pub struct HsvVolume(Vec<[f32; 3]>);

impl HsvVolume {
    /// Builds the 16×16×16 lookup table for hue, saturation and value offsets.
    pub fn new(shift: [f32; 3]) -> Self {
        let mut colors = Vec::with_capacity(SIZE * SIZE * SIZE);
        let source = |i| (i + usize::from(i >= SIZE / 2)) as f32 / SIZE as f32;
        for blue in 0..SIZE {
            for green in 0..SIZE {
                for red in 0..SIZE {
                    colors.push(recolor([source(red), source(green), source(blue)], shift));
                }
            }
        }
        Self(colors)
    }

    /// Evaluates the shift using centered trilinear interpolation.
    pub fn sample(&self, rgb: [f32; 3]) -> [f32; 3] {
        let [(r0, r1, u), (g0, g1, v), (b0, b1, w)] = rgb.map(|channel| {
            let index = (channel * SIZE as f32 - 0.5).clamp(0., (SIZE - 1) as f32);
            let first = index.floor() as usize;
            (first, (first + 1).min(SIZE - 1), index - first as f32)
        });
        let texel = |r, g, b| self.0[(b * SIZE + g) * SIZE + r];
        let line = |g, b| mix(texel(r0, g, b), texel(r1, g, b), u);
        let plane = |b| mix(line(g0, b), line(g1, b), v);
        mix(plane(b0), plane(b1), w)
    }
}

fn mix(a: [f32; 3], b: [f32; 3], fraction: f32) -> [f32; 3] {
    std::array::from_fn(|channel| a[channel] + (b[channel] - a[channel]) * fraction)
}

fn recolor([red, green, blue]: [f32; 3], [hue, saturation, value]: [f32; 3]) -> [f32; 3] {
    let peak = red.max(green).max(blue);
    let chroma = peak - red.min(green).min(blue);
    let value = (peak + value).clamp(0., 1.);
    if chroma == 0. {
        return [value; 3];
    }
    let hue_sixths = if peak == red {
        (green - blue) / chroma
    } else if peak == green {
        2. + (blue - red) / chroma
    } else {
        4. + (red - green) / chroma
    };
    let hue = (hue_sixths / 6. + hue).rem_euclid(1.) * 6.;
    let saturation = (chroma / peak * (1. + saturation)).clamp(0., 1.);
    let sector = hue.floor();
    let fraction = hue - sector;
    let low = value * (1. - saturation);
    let falling = value * (1. - saturation * fraction);
    let rising = value * (1. - saturation * (1. - fraction));
    match sector as u32 % 6 {
        0 => [value, rising, low],
        1 => [falling, value, low],
        2 => [low, value, rising],
        3 => [low, falling, value],
        4 => [rising, low, value],
        _ => [value, low, falling],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_rotates_primaries_and_uses_centered_trilinear_filtering() {
        let shifted = HsvVolume::new([1. / 3., 0., 0.]);
        let color = shifted.sample([1., 0., 0.]);
        assert!(color[0].abs() < 1e-6 && (color[1] - 1.).abs() < 1e-6 && color[2].abs() < 1e-6);
        assert_eq!(
            HsvVolume::new([0., 0.2, 0.]).sample([7.5 / 16.; 3]),
            [7. / 16.; 3]
        );
        let identity = HsvVolume::new([0.; 3]);
        assert_eq!(identity.sample([7.5 / 16., 0., 0.])[0], 7. / 16.);
        assert_eq!(identity.sample([8.5 / 16., 0., 0.])[0], 9. / 16.);
        for component in identity.sample([0.5; 3]) {
            assert!((component - 0.5).abs() < 1e-6);
        }
    }
}
