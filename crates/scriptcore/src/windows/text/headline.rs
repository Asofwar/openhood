//! Rasterize the Swarm headline with the same installed faces as the HUD.
use std::sync::Arc;

use skrifa::{font::Source, GlyphId};
use vello_cpu::{
    color::palette::css::WHITE,
    peniko::{Blob, FontData},
    Glyph, Pixmap, RenderContext, Resources,
};

use super::{installed_sheet, Face, Sheet, DPI};

const SIDE: u16 = 256;
const SIZE: f32 = 24. * DPI / 72.;

pub(crate) fn headline(text: &str) -> Option<Vec<u8>> {
    rasterize(installed_sheet()?, text)
}

fn rasterize(sheet: &Sheet, text: &str) -> Option<Vec<u8>> {
    // Preserve the requested family order where the locale has both faces.
    // Locale-specific stylesheets can also supply a substitute bold face.
    let mut faces: Vec<_> = sheet.faces.iter().collect();
    faces.sort_by_key(|face| {
        let family = if face.matches("HelveticaRounded LT Std Bd") {
            0
        } else if face.matches("Courier New") {
            1
        } else if face
            .names
            .iter()
            .any(|name| name.to_ascii_lowercase().contains("rounded"))
        {
            2
        } else {
            3
        };
        (family, face.italic, !face.bold)
    });
    let primary = *faces.first()?;
    // The headline places the top of the line, while the glyph run expects
    // the baseline. This simple layout advances once per glyph, without pairs.
    let baseline = 128.
        + primary
            .font
            .metrics()
            .scaled_f32(SIZE)
            .h_line()?
            .ascender
            .ceil();
    let mut runs: Vec<(&Face, Vec<Glyph>)> = Vec::new();
    let mut x = 2.;
    for ch in text.chars() {
        if x >= f32::from(SIDE) {
            break;
        }
        let (face, id) = faces
            .iter()
            .copied()
            .find_map(|face| Some((face, face.font.charmap().map_unicode(ch)?)))
            .unwrap_or((primary, GlyphId::new(0)));
        if runs
            .last()
            .map_or(true, |(last, _)| !std::ptr::eq(*last, face))
        {
            runs.push((face, Vec::new()));
        }
        runs.last_mut()?.1.push(Glyph {
            id: id.to_u32(),
            x,
            y: baseline,
        });
        x += face.advance(id, SIZE);
    }
    let mut canvas = RenderContext::new(SIDE, SIDE);
    let mut resources = Resources::new();
    canvas.set_paint(WHITE);
    for (face, glyphs) in &runs {
        let Source::Blob(bytes) = face.font.source() else {
            return None;
        };
        let font = FontData::new(Blob::new(Arc::new(bytes.clone())), 0);
        canvas
            .glyph_run(&mut resources, &font)
            .font_size(SIZE)
            .hint(true)
            .fill_glyphs(glyphs.iter().copied())
            .ok()?;
    }
    canvas.flush();
    let mut pixels = Pixmap::new(SIDE, SIDE);
    canvas.render(&mut pixels, &mut resources);
    Some(headline_dds(pixels.data_as_u8_slice()))
}

/// The second pass replaces every covered shadow pixel with white and the
/// glyph's original coverage. Blending the passes would darken thin strokes.
fn headline_dds(mask: &[u8]) -> Vec<u8> {
    let mut header = [0u32; 32];
    header[0] = u32::from_le_bytes(*b"DDS ");
    header[1] = 124;
    header[2] = 0x100f;
    header[3] = u32::from(SIDE);
    header[4] = u32::from(SIDE);
    header[5] = 4 * u32::from(SIDE);
    header[7] = 1;
    header[19..27].copy_from_slice(&[32, 0x41, 0, 32, 0xff, 0xff00, 0xff0000, 0xff000000]);
    header[27] = 0x1000;
    let mut image = Vec::with_capacity(128 + mask.len());
    image.extend(header.into_iter().flat_map(u32::to_le_bytes));
    let side = usize::from(SIDE);
    for (i, pixel) in mask.chunks_exact(4).enumerate() {
        if pixel[3] != 0 {
            image.extend([255, 255, 255, pixel[3]]);
        } else if i >= side && i % side != 0 {
            image.extend([0, 0, 0, mask[4 * (i - side - 1) + 3]]);
        } else {
            image.extend([0; 4]);
        }
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_headline_preserves_shadow_and_edge_alpha() {
        let mut rgba = vec![0; usize::from(SIDE).pow(2) * 4];
        let stride = 4 * usize::from(SIDE);
        rgba[3] = 255;
        rgba[7] = 128;
        rgba[stride + 7] = 64;
        let image = headline_dds(&rgba);
        let decoded = oh_formats::texture::parse(&image)
            .unwrap()
            .to_rgba8(0)
            .unwrap();
        assert_eq!(
            &decoded[stride..stride + 12],
            &[0, 0, 0, 0, 255, 255, 255, 64, 0, 0, 0, 128]
        );
        assert_eq!(&decoded[2 * stride + 8..2 * stride + 12], &[0, 0, 0, 64]);
    }

    #[test]
    #[ignore = "requires the installed localized fonts"]
    fn installed_fonts_render_a_headline_with_ink_and_shadow() -> anyhow::Result<()> {
        use anyhow::Context;
        let sheet = Sheet::load_configured(super::super::installed_ui_reader()?)?;
        let image = rasterize(&sheet, "+123 Я").context("rasterize installed headline")?;
        let decoded = oh_formats::texture::parse(&image)?.to_rgba8(0)?;
        assert!(decoded.chunks_exact(4).any(|p| p[0] == 255 && p[3] > 0));
        assert!(decoded.chunks_exact(4).any(|p| p[0] == 0 && p[3] > 0));
        assert!(decoded.chunks_exact(4).any(|p| p[3] == 0));
        assert!(decoded.chunks_exact(4).all(|p| matches!(p[0], 0 | 255)));
        Ok(())
    }
}
