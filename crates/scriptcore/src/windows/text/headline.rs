//! Rasterize the Swarm headline with the same installed faces as the HUD.
use std::sync::Arc;

use skrifa::{font::Source, GlyphId};
use vello_cpu::{
    color::palette::css::{BLACK, WHITE},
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
    // The installed stylesheets can substitute a locale's own bold face.
    let primary = sheet.faces.iter().min_by_key(|face| {
        let rounded = face
            .names
            .iter()
            .any(|n| n.to_ascii_lowercase().contains("rounded"));
        (!rounded, face.italic, !face.bold)
    })?;
    let mut runs: Vec<(&Face, Vec<Glyph>)> = Vec::new();
    let mut x = 2.;
    let mut previous: Option<GlyphId> = None;
    for ch in text.chars() {
        if x >= f32::from(SIDE) {
            break;
        }
        let (face, id) = std::iter::once(primary)
            .chain(&sheet.faces)
            .find_map(|face| Some((face, face.font.charmap().map_unicode(ch)?)))
            .unwrap_or((primary, GlyphId::new(0)));
        if runs
            .last()
            .is_none_or(|(last, _)| !std::ptr::eq(*last, face))
        {
            runs.push((face, Vec::new()));
            previous = None;
        }
        if let Some(left) = previous {
            x += face.kerning(left, id, SIZE);
        }
        runs.last_mut()?.1.push(Glyph {
            id: id.to_u32(),
            x,
            y: 128.,
        });
        previous = Some(id);
        x += face.advance(id, SIZE);
    }
    let mut canvas = RenderContext::new(SIDE, SIDE);
    let mut resources = Resources::new();
    for (ink, offset) in [(BLACK, 1.), (WHITE, 0.)] {
        canvas.set_paint(ink);
        for (face, glyphs) in &runs {
            let Source::Blob(bytes) = face.font.source() else {
                return None;
            };
            let font = FontData::new(Blob::new(Arc::new(bytes.clone())), 0);
            canvas
                .glyph_run(&mut resources, &font)
                .font_size(SIZE)
                .fill_glyphs(glyphs.iter().map(|g| Glyph {
                    id: g.id,
                    x: g.x + offset,
                    y: g.y + offset,
                }))
                .ok()?;
        }
    }
    canvas.flush();
    let mut pixels = Pixmap::new(SIDE, SIDE);
    canvas.render(&mut pixels, &mut resources);
    Some(rgba_dds(pixels.data_as_u8_slice()))
}

/// The particle visitor carries an encoded image with straight alpha.
fn rgba_dds(premultiplied: &[u8]) -> Vec<u8> {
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
    let mut image = Vec::with_capacity(128 + premultiplied.len());
    image.extend(header.into_iter().flat_map(u32::to_le_bytes));
    for pixel in premultiplied.chunks_exact(4) {
        let a = u16::from(pixel[3]);
        if a == 0 {
            image.extend([0; 4]);
        } else {
            image.extend(
                pixel[..3]
                    .iter()
                    .map(|c| ((u16::from(*c) * 255 + a / 2) / a) as u8),
            );
            image.push(pixel[3]);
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
        rgba[..8].copy_from_slice(&[0, 0, 0, 255, 64, 64, 64, 64]);
        let image = rgba_dds(&rgba);
        let decoded = oh_formats::texture::parse(&image)
            .unwrap()
            .to_rgba8(0)
            .unwrap();
        assert_eq!(
            &decoded[..12],
            &[0, 0, 0, 255, 255, 255, 255, 64, 0, 0, 0, 0]
        );
    }

    #[test]
    #[ignore = "requires the installed localized fonts"]
    fn installed_fonts_render_a_headline_with_ink_and_shadow() {
        let image = headline("+123 Я").unwrap();
        let decoded = oh_formats::texture::parse(&image)
            .unwrap()
            .to_rgba8(0)
            .unwrap();
        assert!(decoded.chunks_exact(4).any(|p| p[0] == 255 && p[3] > 0));
        assert!(decoded.chunks_exact(4).any(|p| p[0] == 0 && p[3] > 0));
        assert!(decoded.chunks_exact(4).any(|p| p[3] == 0));
    }
}
