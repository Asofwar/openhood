use anyhow::{ensure, Result};
use glam::{Vec2, Vec3};

use crate::preview::{PixelLayout, PreparedCube, PreparedTexture};

const PARABOLOID_SIDE: usize = 128;
const DIFFUSE_SIDE: usize = 32;
const SH_TERMS: usize = 16;
const SPHERE_AREA: f32 = 4.0 * std::f32::consts::PI;
const LUMINANCE: Vec3 = Vec3::new(0.21, 0.67, 0.12);
const STOCK_SATURATION: f32 = 0.4;
const STOCK_INTENSITY: f32 = 0.5;
pub(super) const STOCK_FILTER: [f32; 2] = [STOCK_SATURATION, STOCK_INTENSITY];

/// Reconstructs the stock exterior diffuse probe from its unfiltered RGBA8 capture.
///
/// Output is a six-face, single-level RGBA8 UNORM cube. The dome colors are normalized
/// authored RGB and the face order is +X, -X, +Y, -Y, +Z, -Z with top rows first.
pub(super) fn prepare(
    faces: &[Vec<[u8; 4]>; 6],
    size: u32,
    dome_top: [f32; 3],
    dome_bottom: [f32; 3],
    filter: [f32; 2],
) -> Result<PreparedCube> {
    ensure!((1..=512).contains(&size), "invalid diffuse capture size");
    let side = size as usize;
    ensure!(
        faces.iter().all(|face| face.len() == side * side),
        "invalid diffuse capture face length"
    );
    ensure!(
        dome_top
            .into_iter()
            .chain(dome_bottom)
            .all(|channel| channel.is_finite() && channel >= 0.0),
        "invalid diffuse probe dome color"
    );
    let dome_top = Vec3::from_array(dome_top);
    let dome_bottom = Vec3::from_array(dome_bottom);
    let coefficients = integrate(faces, side, filter);
    let faces = std::array::from_fn(|face| {
        let mut data = Vec::with_capacity(4 * DIFFUSE_SIDE * DIFFUSE_SIDE);
        for y in 0..DIFFUSE_SIDE {
            for x in 0..DIFFUSE_SIDE {
                let uv = Vec2::new(x as f32, y as f32) * (2.0 / (DIFFUSE_SIDE - 1) as f32) - 1.0;
                let direction = face_direction(face, uv).normalize();
                let harmonic = sh_basis(direction)
                    .into_iter()
                    .zip(coefficients)
                    .map(|(term, coefficient)| coefficient * term)
                    .sum::<Vec3>();
                let dome = dome_bottom.lerp(dome_top, 0.5 * (direction.y + 1.0));
                let rgb = harmonic + dome * 255.0;
                data.extend(rgb.to_array().map(quantize_byte));
                data.push(255);
            }
        }
        vec![PreparedTexture {
            size: [DIFFUSE_SIDE as u32; 2],
            row_pitch: 4 * DIFFUSE_SIDE as u32,
            layout: PixelLayout::Rgba8,
            data,
        }]
    });
    Ok(PreparedCube { faces })
}

fn integrate(faces: &[Vec<[u8; 4]>; 6], size: usize, filter: [f32; 2]) -> [Vec3; SH_TERMS] {
    let mut coefficients = [Vec3::ZERO; SH_TERMS];
    let mut area_sum = 0.0;
    for y in 0..PARABOLOID_SIDE {
        for x in 0..PARABOLOID_SIDE {
            // The area LUT uses pixel centers. Only the direction LUT uses endpoints.
            let index = Vec2::new(x as f32, y as f32);
            let center = (index + 0.5) * (2.0 / PARABOLOID_SIDE as f32) - 1.0;
            let radius_squared = center.length_squared();
            if radius_squared > 1.05 {
                continue;
            }
            let area = 4.0 / (1.0 + radius_squared).powi(2);
            area_sum += area;
            let endpoint = index * (2.0 / (PARABOLOID_SIDE - 1) as f32) - 1.0;
            let radius_squared = endpoint.length_squared();
            let direction = Vec3::new(2.0 * endpoint.x, 2.0 * endpoint.y, radius_squared - 1.0)
                / (1.0 + radius_squared);
            for direction in [direction, -direction] {
                let lookup = quantized_direction(direction);
                let pixel = paraboloid_color(sample_cube(faces, size, lookup), filter);
                for (coefficient, term) in coefficients.iter_mut().zip(sh_basis(direction)) {
                    *coefficient += pixel * (area * term);
                }
            }
        }
    }
    coefficients.map(|coefficient| coefficient * (SPHERE_AREA / (2.0 * area_sum)))
}

fn quantized_direction(direction: Vec3) -> Vec3 {
    let encoded = (127.0 * direction + 128.0).to_array();
    Vec3::from_array(encoded.map(|value| f32::from(value as u8))) * (2.0 / 255.0) - 1.0
}

fn paraboloid_color(rgb: Vec3, [saturation, intensity]: [f32; 2]) -> Vec3 {
    let gray = Vec3::splat(rgb.dot(LUMINANCE));
    let filtered = gray.lerp(rgb, saturation) * intensity;
    Vec3::from_array(
        filtered
            .to_array()
            .map(|value| f32::from(quantize_byte(value))),
    )
}

fn quantize_byte(value: f32) -> u8 {
    // Round the clamped UNORM value. Exact device tie behavior can vary.
    value.clamp(0.0, 255.0).round() as u8
}

fn face_direction(face: usize, uv: Vec2) -> Vec3 {
    let Vec2 { x: s, y: t } = uv;
    match face {
        0 => Vec3::new(1.0, -t, -s),
        1 => Vec3::new(-1.0, -t, s),
        2 => Vec3::new(s, 1.0, t),
        3 => Vec3::new(s, -1.0, -t),
        4 => Vec3::new(s, -t, 1.0),
        5 => Vec3::new(-s, -t, -1.0),
        _ => unreachable!("invalid cube face index"),
    }
}

fn sample_cube(faces: &[Vec<[u8; 4]>; 6], size: usize, direction: Vec3) -> Vec3 {
    let Vec3 { x, y, z } = direction;
    let dominant = direction.abs();
    let (face, uv, major) = if dominant.x >= dominant.y && dominant.x >= dominant.z {
        let (face, s) = if x > 0.0 { (0, -z) } else { (1, z) };
        (face, Vec2::new(s, -y), dominant.x)
    } else if dominant.y >= dominant.z {
        let (face, t) = if y > 0.0 { (2, z) } else { (3, -z) };
        (face, Vec2::new(x, t), dominant.y)
    } else {
        let (face, s) = if z > 0.0 { (4, x) } else { (5, -x) };
        (face, Vec2::new(s, -y), dominant.z)
    };
    // Base-level bilinear UNORM sampling. At seams we clamp within the selected face.
    let texel = (((uv / major) * 0.5 + 0.5) * size as f32 - 0.5)
        .clamp(Vec2::ZERO, Vec2::splat((size - 1) as f32));
    let lower = texel.floor();
    let weight = texel - lower;
    let [x, y] = lower.to_array().map(|coordinate| coordinate as usize);
    let next_x = (x + 1).min(size - 1);
    let next_y = (y + 1).min(size - 1);
    let rgb = |x: usize, y: usize| {
        let [r, g, b, _] = faces[face][y * size + x];
        Vec3::new(f32::from(r), f32::from(g), f32::from(b))
    };
    let top = rgb(x, y).lerp(rgb(next_x, y), weight.x);
    let bottom = rgb(x, next_y).lerp(rgb(next_x, next_y), weight.x);
    top.lerp(bottom, weight.y)
}

fn sh_basis(direction: Vec3) -> [f32; SH_TERMS] {
    // Real orthonormal SH with the Condon–Shortley phase, +Z polar axis,
    // and indices l*(l+1)+m. These are the Cartesian polynomials through l=3.
    let Vec3 { x, y, z } = direction;
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    [
        0.282_094_8,
        -0.488_602_52 * y,
        0.488_602_52 * z,
        -0.488_602_52 * x,
        1.092_548_5 * x * y,
        -1.092_548_5 * y * z,
        0.315_391_57 * (3.0 * zz - 1.0),
        -1.092_548_5 * x * z,
        0.546_274_24 * (xx - yy),
        -0.590_043_6 * y * (3.0 * xx - yy),
        2.890_611_4 * x * y * z,
        -0.457_045_8 * y * (5.0 * zz - 1.0),
        0.373_176_34 * z * (5.0 * zz - 3.0),
        -0.457_045_8 * x * (5.0 * zz - 1.0),
        1.445_305_7 * z * (xx - yy),
        -0.590_043_6 * x * (xx - 3.0 * yy),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sh_basis_has_native_axis_order_and_antipodal_parity() {
        assert_eq!(sh_basis(Vec3::X)[1..4], [0.0, 0.0, -0.488_602_52]);
        assert_eq!(sh_basis(Vec3::Y)[1..4], [-0.488_602_52, 0.0, 0.0]);
        assert_eq!(sh_basis(Vec3::Z)[1..4], [0.0, 0.488_602_52, 0.0]);
        let direction = Vec3::new(0.3, 0.4, 0.5).normalize();
        let forward = sh_basis(direction);
        let backward = sh_basis(-direction);
        for (term, (&a, &b)) in forward.iter().zip(&backward).enumerate() {
            let reversal = if (1..4).contains(&term) || term >= 9 {
                -1.0
            } else {
                1.0
            };
            assert_eq!(a, reversal * b);
        }
    }

    #[test]
    fn cube_sampling_respects_dds_faces_and_top_first_rows() {
        let faces = std::array::from_fn(|face| {
            vec![
                [face as u8, 0, 0, 255],
                [face as u8, 200, 0, 255],
                [face as u8, 0, 100, 255],
                [face as u8, 200, 100, 255],
            ]
        });
        for face in 0..6 {
            let top_right = face_direction(face, Vec2::new(0.5, -0.5));
            assert_eq!(
                sample_cube(&faces, 2, top_right),
                Vec3::new(face as f32, 200.0, 0.0)
            );
            assert_eq!(
                sample_cube(&faces, 2, face_direction(face, Vec2::ZERO)),
                Vec3::new(face as f32, 100.0, 50.0),
            );
        }
    }

    #[test]
    fn integrates_a_constant_field_and_adds_the_exterior_dome() -> Result<()> {
        let red = std::array::from_fn(|_| vec![[255, 0, 0, 255]; 4]);
        let coefficients = integrate(&red, 2, STOCK_FILTER);
        assert_eq!(paraboloid_color(Vec3::X * 255., [1., 1.]), Vec3::X * 255.);
        let expected = Vec3::new(67.0, 16.0, 16.0);
        assert!(
            (coefficients[0] * sh_basis(Vec3::Z)[0] - expected)
                .abs()
                .max_element()
                < 0.02
        );
        for coefficient in coefficients[1..4].iter().chain(&coefficients[9..]) {
            assert!(coefficient.abs().max_element() < 1e-6);
        }

        let black = std::array::from_fn(|_| vec![[0, 0, 0, 255]; 4]);
        let top = [100.0 / 255.0; 3];
        let bottom = [80.0 / 255.0; 3];
        let probe = prepare(&black, 2, top, bottom, STOCK_FILTER)?;
        for face in &probe.faces {
            assert_eq!(face.len(), 1);
            assert_eq!(face[0].size, [32; 2]);
            assert_eq!(face[0].row_pitch, 128);
            assert_eq!(face[0].data.len(), 32 * 32 * 4);
        }
        let center = (16 * 32 + 16) * 4;
        assert_eq!(
            probe.faces[2][0].data[center..center + 4],
            [100, 100, 100, 255]
        );
        assert_eq!(
            probe.faces[3][0].data[center..center + 4],
            [80, 80, 80, 255]
        );
        Ok(())
    }

    #[test]
    fn rejects_invalid_face_sizes_and_dome_colors() {
        let faces = std::array::from_fn(|_| vec![[0, 0, 0, 255]; 4]);
        assert!(prepare(&faces, 0, [0.0; 3], [0.0; 3], STOCK_FILTER).is_err());
        assert!(prepare(&faces, 3, [0.0; 3], [0.0; 3], STOCK_FILTER).is_err());
        assert!(prepare(&faces, 2, [f32::NAN; 3], [0.0; 3], STOCK_FILTER).is_err());
        assert!(prepare(&faces, 2, [0.0; 3], [-0.5; 3], STOCK_FILTER).is_err());
        // The evening of the stock sky is brighter than one.
        assert!(prepare(&faces, 2, [0.0; 3], [1.2; 3], STOCK_FILTER).is_ok());
    }
}
