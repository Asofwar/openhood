use super::Format;

pub(super) fn decode(
    format: Format,
    data: &[u8],
    block_bytes: usize,
    width: usize,
    height: usize,
    output: &mut [u8],
) {
    let blocks_per_row = width.div_ceil(4);
    for (index, block) in data.chunks_exact(block_bytes).enumerate() {
        let start_x = (index % blocks_per_row) * 4;
        let start_y = (index / blocks_per_row) * 4;
        let color = if format == Format::Bc1 {
            block
        } else {
            &block[8..]
        };
        let palette = color_palette(color, format == Format::Bc1);
        let indices = u32::from_le_bytes([color[4], color[5], color[6], color[7]]);
        let alpha = match format {
            Format::Bc2 => Some(std::array::from_fn(|i| {
                ((block[i / 2] >> (4 * (i % 2))) & 15) * 17
            })),
            Format::Bc3 => Some(alpha_values(block)),
            _ => None,
        };
        for y in 0..(height - start_y).min(4) {
            for x in 0..(width - start_x).min(4) {
                let pixel = y * 4 + x;
                let mut rgba = palette[((indices >> (2 * pixel)) & 3) as usize];
                if let Some(alpha) = alpha {
                    rgba[3] = alpha[pixel];
                }
                let dest = ((start_y + y) * width + start_x + x) * 4;
                output[dest..dest + 4].copy_from_slice(&rgba);
            }
        }
    }
}

fn color_palette(block: &[u8], bc1: bool) -> [[u8; 4]; 4] {
    let a = u16::from_le_bytes([block[0], block[1]]);
    let b = u16::from_le_bytes([block[2], block[3]]);
    let a_rgb = rgb565(a);
    let b_rgb = rgb565(b);
    if bc1 && a <= b {
        [a_rgb, b_rgb, mix(a_rgb, b_rgb, 1, 1), [0; 4]]
    } else {
        [
            a_rgb,
            b_rgb,
            mix(a_rgb, b_rgb, 2, 1),
            mix(a_rgb, b_rgb, 1, 2),
        ]
    }
}

fn rgb565(value: u16) -> [u8; 4] {
    let r = (value >> 11) as u8;
    let g = ((value >> 5) & 63) as u8;
    let b = (value & 31) as u8;
    [
        (r << 3) | (r >> 2),
        (g << 2) | (g >> 4),
        (b << 3) | (b >> 2),
        255,
    ]
}

fn mix(a: [u8; 4], b: [u8; 4], wa: u16, wb: u16) -> [u8; 4] {
    std::array::from_fn(|i| ((u16::from(a[i]) * wa + u16::from(b[i]) * wb) / (wa + wb)) as u8)
}

fn alpha_values(block: &[u8]) -> [u8; 16] {
    let first = block[0];
    let second = block[1];
    let mut palette = [first, second, 0, 0, 0, 0, 0, 255];
    let end = if first > second { 8 } else { 6 };
    let divisor = (end - 1) as u16;
    for (i, alpha) in palette[2..end].iter_mut().enumerate() {
        let index = (i + 1) as u16;
        *alpha =
            ((u16::from(first) * (divisor - index) + u16::from(second) * index) / divisor) as u8;
    }
    let indices = u64::from_le_bytes([
        block[2], block[3], block[4], block[5], block[6], block[7], 0, 0,
    ]);
    std::array::from_fn(|i| palette[((indices >> (3 * i)) & 7) as usize])
}
