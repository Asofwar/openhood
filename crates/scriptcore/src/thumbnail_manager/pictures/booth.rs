//! A booth shot is an uncompressed level. Only the final sheet gets a
//! compressed mip chain. The HUD can read either DDS or PNG thumbnails.
use super::{photo_resource, scope, windows, Output};
use oh_dbpf::Tgi;
use oh_formats::{texture, types};

pub(super) fn single(rgba: &[u8], [width, height]: [u32; 2]) -> Option<Vec<u8>> {
    if !(1..=512).contains(&width)
        || !(1..=512).contains(&height)
        || rgba.len() != (width * height * 4) as usize
    {
        return None;
    }
    let w = width.next_power_of_two();
    let h = height.next_power_of_two();
    let mut header = [0u32; 32];
    header[0] = u32::from_le_bytes(*b"DDS ");
    header[1] = 124;
    header[2] = 0x100f; // caps, dimensions, pitch and pixel format
    header[3] = h;
    header[4] = w;
    header[5] = w * 4;
    header[7] = 1;
    header[19] = 32;
    header[20] = 0x41; // RGB and alpha
    header[22] = 32;
    header[23..27].copy_from_slice(&[0xff0000, 0xff00, 0xff, 0xff000000]);
    header[27] = 0x1000;
    let mut dds = Vec::with_capacity(128 + (w * h * 4) as usize);
    for word in header {
        dds.extend(word.to_le_bytes());
    }
    for row in rgba.chunks_exact(width as usize * 4) {
        for pixel in row.chunks_exact(4) {
            dds.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
        dds.resize(dds.len() + (w - width) as usize * 4, 255);
    }
    dds.resize(128 + (w * h * 4) as usize, 255);
    Some(dds)
}

fn side(mask: u32) -> Option<usize> {
    // Sheet dimensions are selected by the single requested mask bit,
    // independently of the ThumbnailPhotoboothPicture UI size table.
    match mask {
        1 => Some(32),
        2 => Some(64),
        4 => Some(256),
        8 => Some(512),
        _ => None,
    }
}

struct Pixels {
    size: [usize; 2],
    rgba: Vec<u8>,
}

impl Pixels {
    fn read(data: &[u8]) -> anyhow::Result<Self> {
        let texture = texture::parse(data)?;
        let (w, h) = texture
            .mips()
            .first()
            .ok_or_else(|| anyhow::anyhow!("empty photo"))?
            .dimensions();
        anyhow::ensure!(
            (1..=512).contains(&w) && (1..=512).contains(&h),
            "invalid booth frame"
        );
        Ok(Self {
            size: [w as usize, h as usize],
            rgba: texture.to_rgba8(0)?,
        })
    }

    fn resized(&self, [w, h]: [usize; 2]) -> Vec<u8> {
        let [sw, sh] = self.size;
        if [sw, sh] == [w, h] {
            return self.rgba.clone();
        }
        // Sample at texel centers, including odd dimensions from size overrides.
        let axis = |i: usize, src: usize, dest: usize| {
            let x = ((i as f32 + 0.5) * src as f32 / dest as f32 - 0.5).clamp(0., (src - 1) as f32);
            let floor = x as usize;
            (floor, (floor + 1).min(src - 1), x.fract())
        };
        let mut pixels = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            let (top, bottom, dy) = axis(y, sh, h);
            for x in 0..w {
                let (left, right, dx) = axis(x, sw, w);
                for channel in 0..4 {
                    let at = |u: usize, v: usize| f32::from(self.rgba[(v * sw + u) * 4 + channel]);
                    let row = |v| at(left, v) * (1. - dx) + at(right, v) * dx;
                    pixels.push((row(top) * (1. - dy) + row(bottom) * dy).round() as u8);
                }
            }
        }
        pixels
    }
}

fn compose(side: usize, mut frame: impl FnMut(usize) -> Option<Pixels>) -> Option<Pixels> {
    let mut rgba = vec![255; side * side * 4];
    let half = side / 2;
    for i in 0..4 {
        let x = (i % 2) * half;
        let y = (i / 2) * half;
        let image = frame(i)?;
        let resized;
        let data = if image.size == [half; 2] {
            &image.rgba
        } else {
            resized = image.resized([half; 2]);
            &resized
        };
        for (line, row) in data.chunks_exact(half * 4).enumerate() {
            let offset = ((y + line) * side + x) * 4;
            rgba[offset..offset + row.len()].copy_from_slice(row);
        }
    }
    for row in rgba.chunks_exact_mut(side * 4) {
        row[half * 4..half * 4 + 4].fill(255);
    }
    rgba[half * side * 4..(half + 1) * side * 4].fill(255);
    Some(Pixels {
        size: [side; 2],
        rgba,
    })
}

pub(super) fn assemble(key: Tgi, inputs: [Tgi; 4], mask: u32) -> Option<Output> {
    let side = side(mask)?;
    let (image, extent) = windows::portrait_target(key, 0, mask.trailing_zeros(), 0, 0, 0)?;
    let sheet = compose(side, |i| {
        let source = inputs[i];
        if source.type_id != types::DDS || source.group != 0x0276_a838 {
            return None;
        }
        scope::with_resource(&source, Pixels::read).ok().flatten()
    })?;
    let resource = photo_resource::encode_bc1(&sheet.rgba, [side as u32; 2]).ok()?;
    let output = sheet.resized(extent.map(|v| v as usize));
    let thumbnail = single(&output, extent)?;
    Some(Output {
        resource,
        images: vec![(image, thumbnail)],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_independent_tiles_keep_order_and_a_white_cross() {
        let tile = |i: usize| {
            Some(Pixels {
                size: [2; 2],
                rgba: [(i + 1) as u8, 0, 0, 255].repeat(4),
            })
        };
        let sheet = compose(4, tile).unwrap();
        let at = |x: usize, y: usize| sheet.rgba[(y * 4 + x) * 4];
        assert_eq!([at(0, 0), at(3, 0), at(0, 3), at(3, 3)], [1, 2, 3, 4]);
        for i in 0..4 {
            assert_eq!(at(2, i), 255);
            assert_eq!(at(i, 2), 255);
        }
        assert!(compose(4, |i| (i != 1).then(|| tile(i)).flatten()).is_none());
        assert_eq!(side(4), Some(256));
        assert!(side(3).is_none());
    }

    #[test]
    fn single_level_preserves_alpha_and_pads_without_reversing_rows() {
        let rgba = [
            1, 2, 3, 4, 10, 11, 12, 13, 15, 16, 17, 18, 20, 21, 22, 23, 25, 26, 27, 28, 30, 31, 32,
            33,
        ];
        let bytes = single(&rgba, [3, 2]).unwrap();
        let pixels = Pixels::read(&bytes).unwrap();
        assert_eq!(pixels.size, [4, 2]);
        assert_eq!(pixels.rgba[..12], rgba[..12]);
        assert_eq!(pixels.rgba[12..16], [255; 4]);
        assert_eq!(pixels.rgba[16..28], rgba[12..]);
        assert!(single(&rgba, [3, 3]).is_none());
    }
}
