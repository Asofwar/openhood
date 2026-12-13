//! Opaque BC1 blocks. Fit a colour line, then compare the errors of the
//! three- and four-colour palettes after quantizing the endpoints to RGB565.

type Sample = [f32; 4]; // red, green, blue, luminance
type Axis = [f32; 3];

const LUMA: Axis = [0.30, 0.59, 0.11];
const FLAT: f32 = 1.0e-5;

fn dot(a: Axis, b: Axis) -> f32 {
    (a[0] * b[0] + a[2] * b[2]) + a[1] * b[1]
}

fn rgb([r, g, b, _]: Sample) -> Axis {
    [r, g, b]
}

fn pack([r, g, b, _]: Sample) -> u16 {
    let quantize = |value: f32, max: f32| {
        (value * (256.0 * max / 255.0))
            .round_ties_even()
            .clamp(0., max) as u16
    };
    (quantize(r, 31.) << 11) | (quantize(g, 63.) << 5) | quantize(b, 31.)
}

fn unpack(value: u16) -> Axis {
    [
        f32::from(value >> 11) * (1. / 31.),
        f32::from((value >> 5) & 63) * (1. / 63.),
        f32::from(value & 31) * (1. / 31.),
    ]
}

/// With little variation in brightness, use the principal colour direction.
fn principal(samples: &[Sample; 16], mean: Sample, variance: Sample) -> Axis {
    let mut matrix = [[0.; 3]; 3];
    for i in 0..3 {
        matrix[i][i] = variance[i];
        for j in 0..i {
            let product: f32 = samples.iter().map(|p| p[i] * p[j]).sum();
            let cov = product / 16. - mean[i] * mean[j];
            matrix[i][j] = cov;
            matrix[j][i] = cov;
        }
    }
    let start = (0..3)
        .max_by(|&i, &j| variance[i].total_cmp(&variance[j]))
        .unwrap();
    let mut axis = matrix[start];
    for _ in 0..16 {
        let next = matrix.map(|row| dot(row, axis));
        let norm = dot(next, next).sqrt();
        if norm == 0. {
            return LUMA;
        }
        axis = next.map(|v| v / norm);
    }
    axis
}

fn fit(samples: &[Sample; 16]) -> (Axis, [u16; 2]) {
    let mean: Sample = std::array::from_fn(|c| samples.iter().map(|s| s[c]).sum::<f32>() / 16.);
    let variance: Sample = std::array::from_fn(|c| {
        samples.iter().map(|s| s[c] * s[c]).sum::<f32>() / 16. - mean[c] * mean[c]
    });
    if variance.iter().sum::<f32>() < FLAT {
        return (LUMA, [pack(mean); 2]);
    }
    let axis = if variance[3] > FLAT {
        let cov: Axis = std::array::from_fn(|c| {
            samples.iter().map(|s| s[c] * s[3]).sum::<f32>() / 16. - mean[c] * mean[3]
        });
        let length = dot(cov, cov).sqrt();
        cov.map(|v| v / length)
    } else {
        principal(samples, mean, variance)
    };

    // Use the projected distance from the mean as a weight on each half.
    let mut ends = [[0.; 4]; 2];
    let mut weights = [0.; 2];
    for &point in samples {
        let projection = dot(axis, std::array::from_fn(|i| point[i] - mean[i]));
        let side = usize::from(projection > 0.);
        let weight = projection.abs();
        weights[side] += weight;
        for (sum, value) in ends[side].iter_mut().zip(point) {
            *sum += value * weight;
        }
    }
    for (point, total) in ends.iter_mut().zip(weights) {
        if total == 0. {
            return (axis, [pack(mean); 2]);
        }
        *point = point.map(|c| c / total);
    }
    let span: Sample = std::array::from_fn(|i| ends[1][i] - ends[0][i]);
    let distance = span.iter().map(|v| v * v).sum::<f32>().sqrt();
    if distance > 0. && distance < 1. / 15. {
        // Keep close colours distinguishable at five-bit precision.
        for (i, value) in span.into_iter().enumerate() {
            let margin = value / (31. * distance);
            ends[0][i] -= margin;
            ends[1][i] += margin;
        }
    }
    (axis, ends.map(pack))
}

fn selectors(samples: &[Sample; 16], axis: Axis, a: u16, b: u16) -> (bool, u32) {
    const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let x = dot(unpack(a), axis);
    let y = dot(unpack(b), axis);
    let low = x.min(y);
    let mut range = (x - y).abs();
    if range < FLAT {
        range += 1.;
    }
    let dither = (2. - 16. * range).clamp(0., 1.);
    let three = if a <= b { [0, 2, 1] } else { [1, 2, 0] };
    let four = if a > b { [0, 2, 3, 1] } else { [1, 3, 2, 0] };
    let mut codes = [0; 2];
    let mut errors = [0.; 2];
    for (i, &sample) in samples.iter().enumerate() {
        let position = dot(rgb(sample), axis) - low;
        let offset = dither * (f32::from(BAYER[i]) / 16. - 0.5);
        for (mode, palette) in [three.as_slice(), four.as_slice()].into_iter().enumerate() {
            let last = (palette.len() - 1) as f32;
            let target = position * (range.recip() * last) + offset;
            let index = target.round_ties_even().clamp(0., last);
            errors[mode] += (index - target) * (index - target);
            codes[mode] |= palette[index as usize] << (2 * i);
        }
    }
    let use_three = errors[1] > 2.25 * errors[0];
    (use_three, codes[usize::from(!use_three)])
}

pub(super) fn block(colors: [[u8; 3]; 16]) -> [u8; 8] {
    let samples = colors.map(|pixel| {
        let [r, g, b] = pixel.map(|v| f32::from(v) / 256.);
        [r, g, b, dot([r, g, b], LUMA)]
    });
    let (axis, [mut a, mut b]) = fit(&samples);
    let mut result = [0; 8];
    if a != b {
        let (three, bits) = selectors(&samples, axis, a, b);
        if three != (a < b) {
            std::mem::swap(&mut a, &mut b);
        }
        result[4..].copy_from_slice(&bits.to_le_bytes());
    }
    result[..2].copy_from_slice(&a.to_le_bytes());
    result[2..4].copy_from_slice(&b.to_le_bytes());
    result
}
