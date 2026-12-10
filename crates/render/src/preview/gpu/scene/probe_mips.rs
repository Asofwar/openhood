use anyhow::{ensure, Result};

use crate::preview::{PixelLayout, PreparedCube, PreparedTexture};

type Pixel = [u8; 4];
type CubePixels = [Vec<Pixel>; 6];

const POS_X: usize = 0;
const NEG_X: usize = 1;
const POS_Y: usize = 2;
const NEG_Y: usize = 3;
const POS_Z: usize = 4;
const NEG_Z: usize = 5;

/// Builds the RGBA8 mip chain for a raw exterior capture in DDS face order.
/// Captures outside the supported filter dimensions retain their original level.
pub(super) fn prepare(mut pixels: CubePixels, size: u32) -> Result<PreparedCube> {
    ensure!((1..=512).contains(&size), "invalid reflection capture size");
    let mut side = size as usize;
    ensure!(
        pixels.iter().all(|face| face.len() == side * side),
        "invalid reflection capture face length"
    );
    let filter = size >= 4 && size.is_power_of_two();
    let mut faces: [Vec<PreparedTexture>; 6] = std::array::from_fn(|_| Vec::new());
    loop {
        let next = (filter && side > 1).then(|| reduce_cube(&pixels, side));
        for (chain, face) in faces.iter_mut().zip(pixels) {
            chain.push(PreparedTexture {
                size: [side as u32; 2],
                row_pitch: 4 * side as u32,
                layout: PixelLayout::Rgba8,
                data: face.into_iter().flatten().collect(),
            });
        }
        let Some(next) = next else { break };
        pixels = next;
        side /= 2;
    }
    Ok(PreparedCube { faces })
}

fn reduce_cube(pixels: &CubePixels, side: usize) -> CubePixels {
    let half = side / 2;
    let mut reduced = pixels.each_ref().map(|face| {
        let mut result = Vec::with_capacity(half * half);
        for y in (0..side).step_by(2) {
            for x in (0..side).step_by(2) {
                let top = y * side + x;
                let bottom = top + side;
                result.push(average(
                    average(face[top], face[top + 1]),
                    average(face[bottom], face[bottom + 1]),
                ));
            }
        }
        result
    });
    match half {
        1 => {
            let last = reduced[1..]
                .iter()
                .fold(reduced[0][0], |pixel, face| average(pixel, face[0]));
            for face in &mut reduced {
                face[0] = last;
            }
        }
        2 => join_corners(&mut reduced),
        _ => join_edges(&mut reduced, half),
    }
    reduced
}

fn average(a: Pixel, b: Pixel) -> Pixel {
    std::array::from_fn(|channel| (u16::from(a[channel]) + u16::from(b[channel])).div_ceil(2) as u8)
}

#[derive(Clone, Copy)]
enum Edge {
    Top,
    TopReversed,
    Bottom,
    BottomReversed,
    BottomAfterFirst,
    Left,
    Right,
}

impl Edge {
    fn offset(self, step: usize, size: usize) -> usize {
        let last = size - 1;
        match self {
            Self::Top => step,
            Self::TopReversed => last - step,
            Self::Bottom => last * size + step,
            Self::BottomReversed => last * size + last - step,
            Self::BottomAfterFirst => last * size + step + 1,
            Self::Left => step * size,
            Self::Right => step * size + last,
        }
    }
}

fn join_edges(pixels: &mut CubePixels, size: usize) {
    use Edge::{Bottom, BottomAfterFirst, BottomReversed, Left, Right, Top, TopReversed};

    let short = size - 1;
    // Join in capture order because the writes at corners affect later pairs.
    let pairs = [
        ((POS_Y, Top), (NEG_Z, TopReversed), size),
        ((POS_Y, Bottom), (POS_Z, Top), size),
        ((POS_Y, Left), (NEG_X, Top), short),
        ((POS_Y, Right), (POS_X, TopReversed), short),
        ((NEG_Y, Top), (POS_Z, Bottom), size),
        ((NEG_Y, Bottom), (NEG_Z, BottomReversed), size),
        ((NEG_Y, Left), (NEG_X, BottomReversed), short),
        ((NEG_Y, Right), (POS_X, BottomAfterFirst), short),
        ((NEG_Z, Right), (NEG_X, Left), short),
        ((POS_X, Right), (NEG_Z, Left), short),
        ((POS_Z, Right), (POS_X, Left), short),
        ((NEG_X, Right), (POS_Z, Left), short),
    ];
    for ((a, edge_a), (b, edge_b), count) in pairs {
        for step in 0..count {
            let index_a = edge_a.offset(step, size);
            let index_b = edge_b.offset(step, size);
            let pixel = average(pixels[a][index_a], pixels[b][index_b]);
            pixels[a][index_a] = pixel;
            pixels[b][index_b] = pixel;
        }
    }
}

fn join_corners(pixels: &mut CubePixels) {
    // Each tuple identifies one of the four row-major texels on a 2x2 face.
    let corners = [
        [(POS_Y, 3), (POS_X, 0), (POS_Z, 1)],
        [(POS_Y, 1), (POS_X, 1), (NEG_Z, 0)],
        [(POS_Y, 0), (NEG_X, 0), (NEG_Z, 1)],
        [(POS_Y, 2), (NEG_X, 1), (POS_Z, 0)],
        [(NEG_Y, 0), (NEG_X, 3), (POS_Z, 2)],
        [(NEG_Y, 1), (POS_X, 2), (POS_Z, 3)],
        [(NEG_Y, 3), (POS_X, 3), (NEG_Z, 2)],
        [(NEG_Y, 2), (NEG_X, 2), (NEG_Z, 3)],
    ];
    for corner in corners {
        let [(y, yi), (x, xi), _] = corner;
        // The capture gather overwrites the Z contribution, leaving only Y and X.
        let weighted = |value: u8| (89 * u16::from(value) / 256) as u8;
        let pixel = std::array::from_fn(|channel| {
            weighted(pixels[y][yi][channel]) + weighted(pixels[x][xi][channel])
        });
        for (face, index) in corner {
            pixels[face][index] = pixel;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduces_channels_with_a_rounded_average_for_each_pair() {
        let mut pixels = std::array::from_fn(|_| vec![[0; 4]; 8 * 8]);
        pixels[0][2 * 8 + 2] = [1, 0, 0, 1];
        pixels[0][3 * 8 + 2] = [2, 0, 0, 2];
        pixels[0][3 * 8 + 3] = [1, 0, 0, 1];

        let cube = prepare(pixels, 8).unwrap();
        assert_eq!(cube.faces[0][1].size, [4, 4]);
        assert_eq!(cube.faces[0][1].row_pitch, 16);
        assert_eq!(&cube.faces[0][1].data[20..24], &[2, 0, 0, 2]);
    }

    #[test]
    fn joins_reversed_seams_at_corresponding_coordinates() {
        let mut pixels = std::array::from_fn(|_| vec![[0; 4]; 8 * 8]);
        for row in 0..2 {
            pixels[2][row * 8 + 2..row * 8 + 4].fill([2; 4]);
            pixels[5][row * 8 + 2..row * 8 + 4].fill([29; 4]);
            pixels[5][row * 8 + 4..row * 8 + 6].fill([7; 4]);
        }

        let cube = prepare(pixels, 8).unwrap();
        assert_eq!(&cube.faces[2][1].data[4..8], &[5; 4]);
        assert_eq!(&cube.faces[5][1].data[8..12], &[5; 4]);
    }

    #[test]
    fn writes_the_same_last_pixel_to_each_face() {
        let pixels = std::array::from_fn(|index| vec![[32 * index as u8; 4]; 4 * 4]);

        let cube = prepare(pixels, 4).unwrap();
        assert_eq!(&cube.faces[2][1].data[12..16], &[22; 4]);
        assert_eq!(&cube.faces[0][1].data[0..4], &[22; 4]);
        assert_eq!(&cube.faces[4][1].data[4..8], &[22; 4]);
        for face in &cube.faces {
            assert_eq!(face.len(), 3);
            assert_eq!(face[2].size, [1, 1]);
            assert_eq!(face[2].row_pitch, 4);
            assert_eq!(face[2].data, [35; 4]);
        }
    }

    #[test]
    fn retains_single_level_for_other_capture_sizes() {
        for size in [1, 2, 3, 5] {
            let pixels = std::array::from_fn(|index| vec![[index as u8; 4]; size * size]);
            let cube = prepare(pixels, size as u32).unwrap();
            for (index, face) in cube.faces.iter().enumerate() {
                assert_eq!(face.len(), 1);
                assert_eq!(face[0].data, vec![index as u8; 4 * size * size]);
            }
        }
    }
}
