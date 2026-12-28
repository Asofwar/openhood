use anyhow::Result;

use super::{
    fabric::{byte, sample, size},
    pelt::blend,
};
use crate::preview::PreparedTexture;

/// A corner pair in texture coordinates: left, top, right, bottom.
pub type Area = [f32; 4];

/// One picture of a tattoo. Its four mask channels each carry a color.
pub struct TattooLayer<'a> {
    pub mask: &'a PreparedTexture,
    pub colors: [[f32; 3]; 4],
    pub area: Area,
}

/// The place of `uv` in the area, or none outside of it.
fn inside(uv: [f32; 2], [left, top, right, bottom]: Area) -> Option<[f32; 2]> {
    if !(left..right).contains(&uv[0]) || !(top..bottom).contains(&uv[1]) {
        return None;
    }
    Some([
        (uv[0] - left) / (right - left),
        (uv[1] - top) / (bottom - top),
    ])
}

/// Paints the layers over each other and the result once over the skin. The
/// opacity covers its own area only, as the template draws it.
pub fn apply_tattoo(
    base: &mut PreparedTexture,
    layers: &[TattooLayer<'_>],
    (opacity, area): (f32, Area),
) -> Result<()> {
    let [width, height] = size(base)?;
    for layer in layers {
        size(layer.mask)?;
    }
    for (index, pixel) in base.data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let uv = [
            ((index % width) as f32 + 0.5) / width as f32,
            ((index / width) as f32 + 0.5) / height as f32,
        ];
        let mut ink = [0.; 3];
        let mut last = 0.;
        let mut sum = 0.;
        for layer in layers {
            let Some(place) = inside(uv, layer.area) else {
                continue;
            };
            let mask = sample(layer.mask, place, false);
            for (color, weight) in layer.colors.into_iter().zip(mask) {
                blend(&mut ink, color, weight);
            }
            // The coverage starts from the last channel drawn here.
            last = mask[3];
            sum += mask.iter().sum::<f32>().min(1.);
        }
        let mut coverage = (last + sum).min(1.);
        if inside(uv, area).is_some() {
            coverage *= opacity;
        }
        if coverage == 0. {
            continue;
        }
        let mut color = std::array::from_fn(|channel| f32::from(pixel[channel]) / 255.);
        blend(&mut color, ink, coverage);
        for (channel, value) in pixel.iter_mut().zip(color) {
            *channel = byte(value);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::PixelLayout;

    fn rgba(size: [u32; 2], data: &[u8]) -> PreparedTexture {
        PreparedTexture {
            size,
            row_pitch: size[0] * 4,
            layout: PixelLayout::Rgba8,
            data: data.to_vec(),
        }
    }

    const COLORS: [[f32; 3]; 4] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0., 0., 0.]];

    #[test]
    fn a_tattoo_covers_its_area_with_the_colors_of_its_mask() {
        let mut skin = rgba([2, 1], &[200, 160, 120, 255, 200, 160, 120, 255]);
        let mask = rgba([1, 1], &[0, 255, 0, 0]);
        let layer = TattooLayer {
            mask: &mask,
            colors: COLORS,
            area: [0.5, 0., 1., 1.],
        };
        apply_tattoo(&mut skin, &[layer], (0.5, [0., 0., 1., 1.])).unwrap();
        assert_eq!(skin.data, [200, 160, 120, 255, 100, 208, 60, 255]);
    }

    #[test]
    fn a_later_layer_lies_over_an_earlier_one_and_opacity_keeps_to_its_area() {
        let mut skin = rgba([1, 1], &[255; 4]);
        let red = rgba([1, 1], &[255, 0, 0, 0]);
        let blue = rgba([1, 1], &[0, 0, 255, 0]);
        let layer = |mask| TattooLayer {
            mask,
            colors: COLORS,
            area: [0., 0., 1., 1.],
        };
        apply_tattoo(
            &mut skin,
            &[layer(&red), layer(&blue)],
            (0.5, [0., 0., 0.4, 0.4]),
        )
        .unwrap();
        assert_eq!(skin.data, [0, 0, 255, 255]);
    }
}
