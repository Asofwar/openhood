//! Resolve UI images from the active bridge's VFS, without mounting another installation.

use std::io::Cursor;

use anyhow::{ensure, Context, Result};
use eframe::egui::ColorImage;
use image::{ImageFormat, ImageReader, Limits};

#[derive(Clone)]
pub(super) struct Bitmap {
    size: [usize; 2],
    pixels: Vec<u8>,
}

/// Particle overrides use the HUD's packed image formats and preserve alpha.
pub(in crate::saved_scene) fn particle_image(
    type_id: u32,
    bytes: &[u8],
) -> Result<Option<oh_render::preview::PreparedTexture>> {
    use oh_render::preview::{PixelLayout, PreparedTexture};
    let Some(image) = Bitmap::decode(type_id, bytes, 16384)? else {
        return Ok(None);
    };
    let size = image.size.map(|n| n as u32);
    Ok(Some(PreparedTexture {
        data: image.pixels,
        size,
        row_pitch: size[0] * 4,
        layout: PixelLayout::Rgba8,
    }))
}

impl Bitmap {
    pub(super) fn rgba([width, height]: [u32; 2], pixels: Vec<u8>) -> Result<Self> {
        ensure!(
            u64::from(width) * u64::from(height) * 4 == pixels.len() as u64,
            "incomplete portrait pixels"
        );
        Ok(Self {
            size: [width as usize, height as usize],
            pixels,
        })
    }

    pub(super) fn decode(type_id: u32, bytes: &[u8], max_side: u32) -> Result<Option<Self>> {
        // Shipped packages use a one-byte resource for an intentionally empty slot.
        if bytes == [0] {
            return Ok(None);
        }
        if bytes.starts_with(b"DDS ") {
            let texture = oh_formats::texture::parse(bytes)?;
            let (w, h) = texture
                .mips()
                .first()
                .context("HUD texture has no base level")?
                .dimensions();
            ensure!(
                w <= max_side && h <= max_side,
                "HUD texture exceeds the GPU limit"
            );
            return Ok(Some(Self {
                size: [w as usize, h as usize],
                pixels: texture.to_rgba8(0)?,
            }));
        }
        let format = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            ImageFormat::Png
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            ImageFormat::Jpeg
        } else if type_id == 0x2f7d_0006 {
            ImageFormat::Tga
        } else {
            anyhow::bail!("unrecognized HUD image encoding for type {type_id:08X}");
        };
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(max_side);
        limits.max_image_height = Some(max_side);
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let rgba = reader.decode()?.into_rgba8();
        ensure!(rgba.width() != 0 && rgba.height() != 0, "empty HUD image");
        Ok(Some(Self {
            size: [rgba.width() as usize, rgba.height() as usize],
            pixels: rgba.into_raw(),
        }))
    }

    pub(super) fn image(&self) -> ColorImage {
        ColorImage::from_rgba_unmultiplied(self.size, &self.pixels)
    }

    pub(super) fn apply_mask(&mut self, mask: &Self) -> Result<()> {
        let [width, height] = self.size;
        let [mw, mh] = mask.size;
        let view = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(
            mw as u32,
            mh as u32,
            mask.pixels.as_slice(),
        )
        .context("incomplete HUD mask")?;
        for (i, px) in self.pixels.chunks_exact_mut(4).enumerate() {
            // The mask and the image share UVs, including the half-texel offset.
            let alpha = if self.size == mask.size {
                mask.pixels[i * 4 + 3]
            } else {
                let u = ((i % width) as f32 + 0.5) / width as f32;
                let v = ((i / width) as f32 + 0.5) / height as f32;
                image::imageops::sample_bilinear(&view, u, v).context("invalid HUD mask")?[3]
            };
            px[3] = (u16::from(px[3]) * u16::from(alpha) / 255) as u8;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};

    #[test]
    fn mask_modulates_only_alpha_at_matching_texture_coordinates() -> Result<()> {
        let mut image = Bitmap {
            size: [3, 1],
            pixels: [20, 40, 60, 128].repeat(3),
        };
        let mask = Bitmap {
            size: [2, 1],
            pixels: vec![255, 255, 255, 0, 0, 0, 0, 255],
        };
        image.apply_mask(&mask)?;
        assert_eq!(
            image.pixels,
            [20, 40, 60, 0, 20, 40, 60, 64, 20, 40, 60, 128]
        );
        let mask = Bitmap {
            size: [3, 1],
            pixels: [255, 255, 255, 128].repeat(3),
        };
        image.apply_mask(&mask)?;
        assert_eq!(
            image.pixels,
            [20, 40, 60, 0, 20, 40, 60, 32, 20, 40, 60, 64]
        );
        Ok(())
    }

    #[test]
    fn reads_transparency_and_distinguishes_empty_and_corrupt_resources() -> Result<()> {
        let mut png = Vec::new();
        let pixels = [255, 12, 34, 128, 0, 200, 44, 255];
        PngEncoder::new(&mut png).write_image(&pixels, 2, 1, ExtendedColorType::Rgba8)?;
        let bitmap = Bitmap::decode(0x2f7d_0004, &png, 2)?.unwrap();
        assert_eq!(bitmap.pixels, pixels);
        assert_eq!(bitmap.image().resolution(), [2, 1]);
        assert_eq!(bitmap.image().pixels()[0].a(), 128);
        assert!(Bitmap::decode(0x2f7d_0004, &png, 1).is_err());
        assert!(Bitmap::decode(0x2f7d_0004, &[0], 2)?.is_none());
        assert!(Bitmap::decode(0x2f7d_0004, &png[..11], 2).is_err());
        assert!(Bitmap::decode(0x00b2_d882, b"DDS ", 2).is_err());
        Ok(())
    }
}
