//! CPU sampling for the screenshot surface. Only the parameters needed
//! by these filters survive after reading the installed graphics data.
use super::profile;
use image::{imageops, Rgba, RgbaImage};
use oh_dbpf::Tgi;
use oh_formats::shader_constants::Library;
use std::{
    collections::hash_map::RandomState, fs::File, hash::BuildHasher, io::BufReader, path::PathBuf,
    sync::OnceLock,
};

type Color = [f32; 3];
type Uv = [f32; 2];

struct Parameters {
    grey: Color,
    sepia: Color,
    tint: Color,
    edge: Uv,
    noise: [f32; 4],
    blur_steps: [f32; 8],
    blur_weights: [f32; 8],
    exposure: f32,
    luma: Color,
    pencil: f32,
}

fn register(defs: &[(u32, [f32; 4])], n: u32) -> Option<[f32; 4]> {
    defs.iter()
        .find_map(|&(slot, value)| (n == slot).then_some(value))
}

fn rgb(value: [f32; 4]) -> Color {
    [value[0], value[1], value[2]]
}

impl Parameters {
    fn read() -> Option<Self> {
        let game = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR")?);
        let file = File::open(game.join("Game/Bin/Shaders_Win32.precomp")).ok()?;
        let mut library = Library::open(BufReader::with_capacity(64 * 1024, file))?;
        let mut photo = |name: &str| library.find("PhotographyStyles", None, Some(name));
        let grey = photo("Greyscale")?;
        let sepia = photo("Sepia")?;
        let edge = photo("Vignette")?;
        let noise = photo("FailNoisy")?;
        let blur = photo("FailBlurry")?;
        let paint = library.find("ScreenCaptureEffects", None, None)?;
        let sketch = library.find("ScreenCaptureEffects", None, Some("SketchEffect"))?;
        let colors = library.pixel(sepia)?;
        let offsets = library.vertex(blur)?;
        let [a, b, c, d] = register(&offsets, 2)?;
        let [e, f, g, _] = register(&offsets, 3)?;
        let [center, w1, w2, w3] = library.defaults(blur, 0)?;
        let [w7, w6, w5, w4] = library.defaults(blur, 4)?;
        let [scale, bias, _, _] = register(&library.pixel(edge)?, 0)?;
        Some(Self {
            grey: rgb(register(&library.pixel(grey)?, 0)?),
            sepia: rgb(register(&colors, 0)?),
            tint: rgb(register(&colors, 1)?),
            edge: [scale, bias],
            noise: register(&library.pixel(noise)?, 0)?,
            blur_steps: [0., a, b, c, d, e, f, g],
            blur_weights: [center, w1, w2, w3, w4, w5, w6, w7],
            exposure: register(&library.pixel(blur)?, 2)?[0],
            luma: rgb(register(&library.pixel(paint)?, 3)?),
            pencil: register(&library.pixel(sketch)?, 2)?[0],
        })
    }

    fn get() -> Option<&'static Self> {
        static PARAMS: OnceLock<Parameters> = OnceLock::new();
        if let Some(loaded) = PARAMS.get() {
            return Some(loaded);
        }
        let value = Self::read()?;
        Some(PARAMS.get_or_init(|| value))
    }
}

fn texture(name: &str) -> Option<RgbaImage> {
    let key = Tgi {
        type_id: oh_formats::types::DDS,
        group: 0,
        instance: crate::clip_ids::name_hash(name.as_bytes()),
    };
    let bytes = crate::resources::read_installed_resource(key).ok()?;
    let dds = oh_formats::texture::parse(&bytes).ok()?;
    let (w, h) = dds.mips().first()?.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    RgbaImage::from_raw(w, h, dds.to_rgba8(0).ok()?)
}

fn dot(x: Color, y: Color) -> f32 {
    x[0] * y[0] + x[1] * y[1] + x[2] * y[2]
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn axis(coord: f32, size: u32, repeat: bool) -> (u32, u32, f32) {
    let s = if repeat {
        coord.rem_euclid(1.)
    } else {
        coord.clamp(0., 1.)
    };
    let u = s * size as f32 - 0.5;
    let i = u.floor() as i64;
    let address = |i: i64| {
        if repeat {
            i.rem_euclid(i64::from(size)) as u32
        } else {
            i.clamp(0, i64::from(size) - 1) as u32
        }
    };
    (address(i), address(i + 1), u - i as f32)
}

fn sample(image: &RgbaImage, [u, v]: Uv, repeat: bool) -> Color {
    let (x0, x1, dx) = axis(u, image.width(), repeat);
    let (y0, y1, dy) = axis(v, image.height(), repeat);
    let [p, q, r, s] = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| image.get_pixel(x, y));
    std::array::from_fn(|i| {
        let top = mix(p[i] as f32, q[i] as f32, dx);
        let bottom = mix(r[i] as f32, s[i] as f32, dx);
        mix(top, bottom, dy) / 255.
    })
}

fn transform(image: &mut RgbaImage, filter: impl Fn(Uv, Color) -> Color) {
    let (w, h) = image.dimensions();
    for (x, y, p) in image.enumerate_pixels_mut() {
        let uv = [(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32];
        let source = rgb(p.0.map(|v| f32::from(v) / 255.));
        let [r, g, b] = filter(uv, source).map(|v| (v * 255.).round().clamp(0., 255.) as u8);
        *p = Rgba([r, g, b, p[3]]);
    }
}

fn paint(
    image: &mut RgbaImage,
    parameters: &Parameters,
    selected: profile::Selected,
    sketch: bool,
) -> Option<()> {
    let distortion = texture(selected.distortion)?;
    let [value, red, green, blue] = selected.ramps.map(texture);
    let value = value?;
    let channels = if sketch {
        None
    } else {
        Some([red?, green?, blue?])
    };
    let [warp, bleed, color, amount] = selected.controls;
    let source = image.clone();
    transform(image, |uv, _| {
        let map = sample(&distortion, uv, false);
        let pos = std::array::from_fn(|i| mix(uv[i], map[i], warp));
        let input = sample(&source, pos, false);
        let Some(channels) = &channels else {
            let pencil = sample(&distortion, [uv[0] + bleed, uv[1] + color], true)[2];
            let intensity = pencil + dot(input, [parameters.pencil; 3]);
            return sample(&value, [intensity, 0.], false);
        };
        let gain = mix(1., map[2], amount);
        let adjusted = input.map(|v| v * gain);
        let base = sample(&value, [dot(adjusted, parameters.luma), 0.], false);
        let mut tint = [0.; 3];
        for i in 0..3 {
            let color = sample(&channels[i], [adjusted[i], 0.], false);
            for j in 0..3 {
                let weight = if i == j { 1. } else { bleed };
                tint[j] += color[j] * weight;
            }
        }
        std::array::from_fn(|i| mix(base[i], tint[i], color))
    });
    Some(())
}

fn blur(image: &mut RgbaImage, params: &Parameters, [width, height]: [u32; 2], slope: f32) {
    let input = image.clone();
    let [dx, dy] = [1. / width as f32, slope / height as f32];
    transform(image, |[u, v], center| {
        let mut color = center.map(|x| x * params.blur_weights[0]);
        for (&offset, &weight) in params.blur_steps[1..].iter().zip(&params.blur_weights[1..]) {
            for step in [-offset, offset] {
                let tap = sample(&input, [u + step * dx, v + step * dy], false);
                for i in 0..3 {
                    color[i] += tap[i] * weight;
                }
            }
        }
        color.map(|x| x * params.exposure)
    });
}

fn seed() -> Option<u64> {
    // Optical variation should not advance the script simulation RNG.
    Some(RandomState::new().hash_one(crate::photo_resource::counter().ok()?))
}

pub(super) fn apply(
    mut image: RgbaImage,
    region: [u32; 2],
    style: u32,
    skill: u32,
) -> Option<RgbaImage> {
    match style {
        // Plain and Bloomy request PassThrough. Bloom, when enabled,
        // has already been applied to the source scene by this point.
        0 | 1 | 4 | 10 => (),
        2 | 3 => {
            let params = Parameters::get()?;
            let (curve, tint) = if style == 2 {
                (params.grey, [1.; 3])
            } else {
                (params.sepia, params.tint)
            };
            transform(&mut image, |_, source| {
                let value = dot(source, curve);
                tint.map(|c| c * value)
            });
        }
        5..=8 | 15 => {
            let selected = profile::select(style, skill, seed()?)?;
            paint(&mut image, Parameters::get()?, selected, style == 15)?;
        }
        9 => {
            let [scale, bias] = Parameters::get()?.edge;
            transform(&mut image, |pos, source| {
                let [x, y] = pos.map(|c| c * scale + bias);
                let gain = (scale - x * x - y * y).clamp(0., 1.);
                source.map(|c| c * gain)
            });
        }
        11 | 12 => {
            let overlay = texture(if style == 11 {
                "GnomeFail"
            } else {
                "Fingerfail"
            })?;
            let (w, h) = image.dimensions();
            let width = if style == 11 {
                let aspect = overlay.width() as f32 / overlay.height() as f32;
                (w as f32 * aspect * region[1] as f32 / region[0] as f32)
                    .round()
                    .clamp(1., w as f32) as u32
            } else {
                w
            };
            let overlay = imageops::resize(&overlay, width, h, imageops::FilterType::Triangle);
            imageops::overlay(&mut image, &overlay, 0, 0);
        }
        13 => {
            let slope = (seed()? as i32) as f32 / -(i32::MIN as f32);
            blur(&mut image, Parameters::get()?, region, slope);
        }
        14 => {
            let noise = texture("NoiseFail")?;
            let [fine, coarse, strength, base] = Parameters::get()?.noise;
            transform(&mut image, |uv, mut source| {
                for density in [fine, coarse] {
                    let grain = sample(&noise, uv.map(|v| v * density), true);
                    for i in 0..3 {
                        source[i] *= base - grain[i] * strength;
                    }
                }
                source
            });
        }
        _ => return None,
    }
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sampling_uses_pixel_centers_and_wraps_both_neighbors() {
        let palette = RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        assert_eq!(sample(&palette, [0., 0.], false), [1., 0., 0.]);
        assert_eq!(sample(&palette, [0., 0.], true), [0.5, 0., 0.5]);
        assert_eq!(sample(&palette, [1.75, 0.5], true), [0., 0., 1.]);
    }

    #[test]
    fn passthrough_does_not_reapply_bloom() {
        let source = RgbaImage::from_pixel(1, 1, Rgba([10, 20, 30, 77]));
        assert_eq!(apply(source.clone(), [2, 1], 10, 0), Some(source));
    }
}
