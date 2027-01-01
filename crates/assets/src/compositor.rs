//! CPU renderer shared by saved material previews and live design mode.
//! All raster data is tightly packed straight-alpha RGBA8.

use anyhow::{bail, ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::character_materials::{HsvVolume, Recipe, Step};
use std::{collections::BTreeMap, sync::LazyLock};

const DRAW_FABRIC: u32 = 0x0342_10a5;
const CHANNEL_SELECT: u32 = 0x1e36_3b9b;
const COLOR_FILL: u32 = 0x9cd1_269d;
const DRAW_IMAGE: u32 = 0xa152_00b1;
const SET_TARGET: u32 = 0xd6bd_8695;
const HSV_TO_RGB: u32 = 0xdc09_84b9;

const IMAGE_KEY: u32 = 0xf6cc_8471;
const MASK_KEY: u32 = 0x49de_3b16;
const MASK_BIAS: u32 = 0x3a32_60e6;
const MASK_SELECT: u32 = 0x1f09_1259;
const REMAPPED_CHANNEL_SELECT: u32 = 0x8908_05db;
const SOURCE_BLEND: u32 = 0xe055_ee36;
const DESTINATION_BLEND: u32 = 0x048f_7567;
const FULL_RECT: [f32; 4] = [0., 0., 1., 1.];

/// A decoded input or composited output, one base level.
pub struct Raster {
    /// Pixel width and height.
    pub size: [u32; 2],
    /// RGBA8 pixels in row-major order.
    pub data: Vec<u8>,
}

/// Render a TXTC at the supplied size. Catalog object recipes with no explicit
/// size use the authored multiplier image to determine the atlas dimensions.
pub fn compose(
    recipe: &Recipe,
    size: Option<[u32; 2]>,
    limit: u32,
    load: impl FnMut(Tgi) -> Result<Raster>,
) -> Result<Raster> {
    compose_with_dimensions(recipe, size, None, limit, load)
}

/// Select an explicit output extent, the authored multiplier atlas, the
/// template's size or the base mask, in that order. Tiled child fabrics do
/// not set the dimensions of their parent.
pub fn compose_with_dimensions(
    recipe: &Recipe,
    size: Option<[u32; 2]>,
    dimensions: Option<[u32; 2]>,
    limit: u32,
    mut load: impl FnMut(Tgi) -> Result<Raster>,
) -> Result<Raster> {
    let limit = limit.min(2048);
    let mut images = BTreeMap::new();
    collect_images(recipe, &mut images, &mut load, 0, &mut 0)?;
    let size = match size {
        Some(size) => size,
        None => atlas_size(recipe, &images, dimensions)?,
    };
    execute(recipe, size, &images, limit)
}

fn atlas_size(
    recipe: &Recipe,
    images: &BTreeMap<Tgi, Raster>,
    dimensions: Option<[u32; 2]>,
) -> Result<[u32; 2]> {
    // This PC diffuse recipe family has a single full-size multiplier pass.
    // Stand-in masks, stencils and tiled fabrics may have different dimensions.
    let mut sizes = recipe.steps.iter().filter_map(|step| {
        if step.id == Some(DRAW_IMAGE)
            && word(step, SOURCE_BLEND) == Some(8)
            && word(step, DESTINATION_BLEND) == Some(2)
        {
            Some(images.get(&reference(step, IMAGE_KEY)?)?.size)
        } else {
            None
        }
    });
    let Some(size) = sizes.next() else {
        if let Some(extent) = dimensions {
            return Ok(extent);
        }
        let image = |step: &Step, key| images.get(&reference(step, key)?).map(|image| image.size);
        return recipe
            .steps
            .iter()
            .find_map(|step| {
                if matches!(step.id, Some(CHANNEL_SELECT | REMAPPED_CHANNEL_SELECT)) {
                    image(step, IMAGE_KEY)
                } else {
                    image(step, MASK_KEY)
                }
            })
            .or_else(|| recipe.steps.iter().find_map(|step| image(step, IMAGE_KEY)))
            .context("missing object TXTC atlas dimensions");
    };
    ensure!(
        sizes.all(|other| other == size),
        "conflicting object TXTC atlas sizes"
    );
    Ok(size)
}

fn collect_images(
    recipe: &Recipe,
    images: &mut BTreeMap<Tgi, Raster>,
    load: &mut impl FnMut(Tgi) -> Result<Raster>,
    depth: usize,
    bytes: &mut usize,
) -> Result<()> {
    ensure!(depth < 32, "too many nested TXTF programs");
    for key in recipe.steps.iter().flat_map(|step| {
        let mask = (word(step, MASK_BIAS).unwrap_or(0) != 0)
            .then(|| reference(step, MASK_KEY))
            .flatten();
        [reference(step, IMAGE_KEY), mask].into_iter().flatten()
    }) {
        if let std::collections::btree_map::Entry::Vacant(entry) = images.entry(key) {
            let image = load(key)?;
            let [w, h] = image.size;
            ensure!(
                w != 0
                    && h != 0
                    && w.max(h) <= 16384
                    && u64::from(w) * u64::from(h) * 4 == image.data.len() as u64,
                "invalid TXTC image dimensions"
            );
            *bytes += image.data.len();
            ensure!(
                *bytes <= 256 * 1024 * 1024,
                "TXTC inputs exceed the image budget"
            );
            entry.insert(image);
        }
    }
    for embedded in &recipe.embedded {
        collect_images(&embedded.recipe, images, load, depth + 1, bytes)?;
    }
    Ok(())
}

fn execute(
    recipe: &Recipe,
    [width, height]: [u32; 2],
    images: &BTreeMap<Tgi, Raster>,
    limit: u32,
) -> Result<Raster> {
    // Limit both simultaneous allocations and repeated expansion of a
    // shared child by multiple fabric steps.
    render(
        recipe,
        [width, height],
        images,
        limit,
        &mut (256 * 1024 * 1024),
    )
}

fn render(
    recipe: &Recipe,
    [width, height]: [u32; 2],
    images: &BTreeMap<Tgi, Raster>,
    limit: u32,
    budget: &mut usize,
) -> Result<Raster> {
    ensure!(
        width != 0 && height != 0 && width.max(height) <= limit,
        "invalid TXTC target dimensions"
    );
    *budget = budget
        .checked_sub(width as usize * height as usize * 8)
        .context("TXTC target budget exhausted")?;
    let target = || Raster {
        size: [width, height],
        data: vec![0; (width * height * 4) as usize],
    };
    let mut primary = target();
    let mut secondary = target();
    let mut use_secondary = false;
    for step in &recipe.steps {
        let id = step.id.context("missing TXTC operation")?;
        let area = Area::read(step, images)?;
        let rotation = f32::from_bits(word(step, 0x49f9_96db).unwrap_or(0));
        ensure!(rotation.is_finite(), "invalid TXTC rotation");
        let (sin, cos) = rotation.sin_cos();
        if id == SET_TARGET {
            use_secondary = match word(step, 0xa2c9_1332).unwrap_or(0x021e_9cd2) {
                0x021e_9cd2 => false,
                0x021e_9cd4 => true,
                _ => bail!("unsupported TXTC target"),
            };
            continue;
        }
        let (target, alternate) = if use_secondary {
            (&mut secondary, &primary)
        } else {
            (&mut primary, &secondary)
        };
        let source = || {
            reference(step, IMAGE_KEY)
                .and_then(|key| images.get(&key))
                .context("missing TXTC source image")
        };
        // The other target, if the step names one, or its image.
        let drawn = || match word(step, 0x8a70_06db) {
            None => source(),
            Some(0x021e_9cd3) if use_secondary => Ok(alternate),
            Some(0x021e_9cd5) if !use_secondary => Ok(alternate),
            _ => bail!("unsupported TXTC image source target"),
        };
        let rect = vector(step, 0xa3aa_fc98).unwrap_or(FULL_RECT);
        ensure!(
            rect.iter().all(|x| x.is_finite()),
            "invalid TXTC source rectangle"
        );
        let filtered = byte(step, 0xe27f_e962) != Some(0);
        let wrap = id == DRAW_FABRIC || byte(step, 0x655f_d973) == Some(0);
        let place = |i: usize, turned: f32| rect[i] + turned * (rect[i + 2] - rect[i]);
        let size = [width, height];
        // Without a turn the column alone gives the texel across, and the row
        // the one down, so neither is worked out again for every pixel.
        let sampler = |image| Sampler {
            units: &UNITS,
            image,
            taps: (rotation == 0.).then(|| {
                std::array::from_fn(|i| {
                    let taps = area.axis(i, size[i]).into_iter();
                    taps.map(|u| {
                        let turned = 0.5 + (u.unwrap_or(0.) - 0.5);
                        Tap::new(place(i, turned), image.size[i], wrap, filtered)
                    })
                    .collect()
                })
            }),
            turned: move |[u, v]: [f32; 2]| {
                let (x, y) = (u - 0.5, v - 0.5);
                [
                    place(0, 0.5 + x * cos + y * sin),
                    place(1, 0.5 + y * cos - x * sin),
                ]
                .map(|u| (u, wrap, filtered))
            },
        };
        let blend = if byte(step, 0xfbf3_10c7) == Some(1) {
            (
                word(step, SOURCE_BLEND).unwrap_or(0),
                word(step, DESTINATION_BLEND).unwrap_or(0),
            )
        } else {
            (1, 0)
        };
        let writes = word(step, 0xb07b_3b93).unwrap_or(15);
        match id {
            COLOR_FILL => {
                let [b, g, r, a] = word(step, 0xb017_48da).unwrap_or(0).to_le_bytes();
                let color = [r, g, b, a].map(normalize);
                area.draw(target, writes, blend, |_, _| color)?;
            }
            CHANNEL_SELECT | REMAPPED_CHANNEL_SELECT => {
                let image = drawn()?;
                let channels = vector(step, 0xd0e6_9002).unwrap_or([1., 0., 0., 0.]);
                ensure!(
                    channels.into_iter().all(|x| x.is_finite()),
                    "invalid TXTC channels"
                );
                let image = sampler(image);
                area.draw(target, writes, blend, |at, uv| {
                    let value: f32 = image
                        .sample(at, uv)
                        .into_iter()
                        .zip(channels)
                        .map(|(a, b)| a * b)
                        .sum();
                    // The game's shader writes it to every channel, the write mask selects.
                    [value; 4]
                })?;
            }
            DRAW_FABRIC => {
                let key = reference(step, 0xdcff_6d7b).context("missing TXTC fabric key")?;
                let fabric = recipe
                    .embedded
                    .iter()
                    .find(|fabric| fabric.key == Some(key))
                    .context("missing inline TXTF")?;
                let size =
                    [0x182e_64eb, 0x4c47_d5c0].map(|property| word(step, property).unwrap_or(256));
                let image = render(&fabric.recipe, size, images, limit, budget)?;
                let image = sampler(&image);
                area.draw(target, writes, blend, |at, uv| image.sample(at, uv))?;
            }
            DRAW_IMAGE => {
                let image = sampler(drawn()?);
                area.draw(target, writes, blend, |at, uv| image.sample(at, uv))?;
            }
            HSV_TO_RGB => {
                let image = source()?;
                let [h, s, v, _] = vector(step, 0xb67c_2ef8).unwrap_or([0.; 4]);
                ensure!(
                    [h, s, v].into_iter().all(f32::is_finite),
                    "invalid TXTC HSV shift"
                );
                let volume = HsvVolume::new([h, s, v]);
                let image = sampler(image);
                area.draw(target, writes, blend, |at, uv| {
                    let [r, g, b, a] = image.sample(at, uv);
                    let [r, g, b] = volume.sample([r, g, b]);
                    [r, g, b, a]
                })?;
            }
            _ => bail!("unsupported object TXTC operation {id:08X}"),
        }
    }
    Ok(primary)
}

fn reference(step: &Step, property: u32) -> Option<Tgi> {
    step.references
        .iter()
        .find(|field| field.property == property)?
        .key
}

fn parameter(step: &Step, property: u32) -> Option<&[u8]> {
    Some(
        &step
            .parameters
            .iter()
            .find(|field| field.property == property)?
            .value,
    )
}

fn word(step: &Step, property: u32) -> Option<u32> {
    Some(u32::from_le_bytes(
        parameter(step, property)?.try_into().ok()?,
    ))
}

fn byte(step: &Step, property: u32) -> Option<u8> {
    let [value] = *parameter(step, property)? else {
        return None;
    };
    Some(value)
}

fn vector(step: &Step, property: u32) -> Option<[f32; 4]> {
    let bytes = parameter(step, property)?;
    if bytes.len() != 16 {
        return None;
    }
    let mut values = [0.; 4];
    for (value, chunk) in values.iter_mut().zip(bytes.chunks_exact(4)) {
        *value = f32::from_le_bytes(chunk.try_into().ok()?);
    }
    Some(values)
}

fn normalize(byte: u8) -> f32 {
    f32::from(byte) / 255.
}

/// [`normalize`] of every byte. Loops take the reference once.
static UNITS: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|i| normalize(i as u8)));

/// Rounds halves up like `f32::round`, which is a library call on x86-64.
fn quantize(value: f32) -> u8 {
    let scaled = value.clamp(0., 1.) * 255.;
    let whole = scaled as u8;
    whole + u8::from(scaled - f32::from(whole) >= 0.5)
}

struct Area<'a> {
    bounds: [f32; 4],
    mask: Option<(&'a Raster, [f32; 4], f32)>,
}

impl<'a> Area<'a> {
    fn read(step: &Step, images: &'a BTreeMap<Tgi, Raster>) -> Result<Self> {
        let bounds = vector(step, 0xe1d6_d01f).unwrap_or(FULL_RECT);
        ensure!(
            bounds.into_iter().all(f32::is_finite),
            "invalid TXTC destination rectangle"
        );
        let bias = f32::from_bits(word(step, MASK_BIAS).unwrap_or(0));
        let mask = if bias != 0.0 {
            let select = vector(step, MASK_SELECT).unwrap_or([0.; 4]);
            ensure!(
                bias.is_finite() && select.into_iter().all(f32::is_finite),
                "invalid TXTC mask"
            );
            let image = reference(step, MASK_KEY)
                .and_then(|k| images.get(&k))
                .context("missing TXTC mask")?;
            Some((image, select, bias))
        } else {
            None
        };
        Ok(Self { bounds, mask })
    }

    /// The local coordinate of every pixel along one axis, `None` outside.
    fn axis(&self, i: usize, size: u32) -> Vec<Option<f32>> {
        let extent = self.bounds[i + 2] - self.bounds[i];
        (0..size)
            .map(|index| {
                let point = (index as f32 + 0.5) / size as f32;
                if self.bounds == FULL_RECT {
                    return Some(point);
                }
                let local = (point - self.bounds[i]) / extent;
                (extent != 0. && (0.0..1.0).contains(&local)).then_some(local)
            })
            .collect()
    }

    fn draw(
        &self,
        target: &mut Raster,
        writes: u32,
        (source_blend, target_blend): (u32, u32),
        mut evaluate: impl FnMut([usize; 2], [f32; 2]) -> [f32; 4],
    ) -> Result<()> {
        ensure!(
            writes & !15 == 0 && source_blend <= 10 && target_blend <= 10,
            "unsupported TXTC write or blend mode"
        );
        let [columns, rows] = std::array::from_fn(|i| self.axis(i, target.size[i]));
        let mask = self.mask.map(|(image, select, bias)| {
            let taps: [Vec<Tap>; 2] = std::array::from_fn(|i| {
                let size = target.size[i];
                (0..size)
                    .map(|index| (index as f32 + 0.5) / size as f32)
                    .map(|point| Tap::new(point, image.size[i], false, true))
                    .collect()
            });
            (image, taps, select, bias)
        });
        let width = columns.len();
        let units = &*UNITS;
        for (y, line) in target.data.chunks_exact_mut(width * 4).enumerate() {
            let Some(v) = rows[y] else { continue };
            for (x, pixel) in line.chunks_exact_mut(4).enumerate() {
                let Some(u) = columns[x] else { continue };
                if let Some((image, taps, select, bias)) = &mask {
                    let coverage = fetch(units, image, taps[0][x], taps[1][y])
                        .into_iter()
                        .zip(select)
                        .map(|(x, y)| x * y)
                        .sum::<f32>();
                    if coverage + bias < 0.0 {
                        continue;
                    }
                }
                let source = evaluate([x, y], [u, v]);
                let mixed = if (source_blend, target_blend) == (1, 0) {
                    source
                } else {
                    let old = unpack(units, pixel);
                    let new = factors(source_blend, source, old);
                    let kept = factors(target_blend, source, old);
                    std::array::from_fn(|i| source[i] * new[i] + old[i] * kept[i])
                };
                let mixed = mixed.map(quantize);
                for channel in 0..4 {
                    if writes & (1 << channel) != 0 {
                        pixel[channel] = mixed[channel];
                    }
                }
            }
        }
        Ok(())
    }
}

/// The weight a blend mode gives every channel.
fn factors(mode: u32, source: [f32; 4], old: [f32; 4]) -> [f32; 4] {
    match mode {
        0 => [0.; 4],
        1 => [1.; 4],
        2 => source,
        3 => source.map(|x| 1. - x),
        4 => [source[3]; 4],
        5 => [1. - source[3]; 4],
        6 => [old[3]; 4],
        7 => [1. - old[3]; 4],
        8 => old,
        9 => old.map(|x| 1. - x),
        10 => {
            let least = source[3].min(1. - old[3]);
            [least, least, least, 1.]
        }
        _ => unreachable!(),
    }
}

fn unpack(units: &[f32; 256], pixel: &[u8]) -> [f32; 4] {
    [pixel[0], pixel[1], pixel[2], pixel[3]].map(|byte| units[usize::from(byte)])
}

/// The two texels a coordinate falls between, and its way from one to the other.
#[derive(Clone, Copy)]
struct Tap {
    lower: usize,
    upper: usize,
    part: f32,
}

impl Tap {
    fn new(u: f32, size: u32, repeat: bool, filtered: bool) -> Self {
        let u = if repeat {
            u.rem_euclid(1.)
        } else {
            u.clamp(0., 1.)
        };
        let texel = u * size as f32;
        let position = if filtered { texel - 0.5 } else { texel.floor() };
        let lower = position.floor();
        let coordinate = |x: i32| {
            let size = size as i32;
            (if repeat {
                x.rem_euclid(size)
            } else {
                x.clamp(0, size - 1)
            }) as usize
        };
        Self {
            lower: coordinate(lower as i32),
            upper: coordinate(lower as i32 + 1),
            part: position - lower,
        }
    }
}

/// An image as one step reads it: texels per column and row, or a turned
/// position (with its wrapping and filtering) for every pixel.
struct Sampler<'a, F> {
    units: &'static [f32; 256],
    image: &'a Raster,
    taps: Option<[Vec<Tap>; 2]>,
    turned: F,
}

impl<F: Fn([f32; 2]) -> [(f32, bool, bool); 2]> Sampler<'_, F> {
    fn sample(&self, [x, y]: [usize; 2], uv: [f32; 2]) -> [f32; 4] {
        if let Some([columns, rows]) = &self.taps {
            return fetch(self.units, self.image, columns[x], rows[y]);
        }
        let [across, down] = (self.turned)(uv);
        let tap = |(u, wrap, filtered), size| Tap::new(u, size, wrap, filtered);
        let [width, height] = self.image.size;
        fetch(
            self.units,
            self.image,
            tap(across, width),
            tap(down, height),
        )
    }
}

fn fetch(units: &[f32; 256], texture: &Raster, x: Tap, y: Tap) -> [f32; 4] {
    let width = texture.size[0] as usize;
    let texel = |x, y| {
        let start = (y * width + x) * 4;
        unpack(units, &texture.data[start..start + 4])
    };
    let corner = texel(x.lower, y.lower);
    // Images of the size of the target mostly fall on whole texels.
    if x.part == 0. && y.part == 0. {
        return corner;
    }
    let (across, below) = (texel(x.upper, y.lower), texel(x.lower, y.upper));
    let opposite = texel(x.upper, y.upper);
    std::array::from_fn(|channel| {
        let top = corner[channel] * (1. - x.part) + across[channel] * x.part;
        let bottom = below[channel] * (1. - x.part) + opposite[channel] * x.part;
        top * (1. - y.part) + bottom * y.part
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiplier_precedes_template_dimensions_and_mask() {
        use oh_formats::character_materials::{PropertyReference, StepParameter};
        let texture = |instance| Tgi {
            type_id: 0x00b2_d882,
            group: 0,
            instance,
        };
        let image = |size| Raster {
            size,
            data: vec![0; (size[0] * size[1] * 4) as usize],
        };
        let images = BTreeMap::from([(texture(1), image([8, 4])), (texture(2), image([4, 2]))]);
        let property = |property, value: u32| StepParameter {
            property,
            encoding: 3,
            value: value.to_le_bytes().to_vec(),
        };
        let source = |id, key, parameters| Step {
            id: Some(id),
            parameters,
            references: vec![PropertyReference {
                property: IMAGE_KEY,
                key: Some(key),
            }],
        };
        let mut recipe = Recipe {
            version: 8,
            part_type: 4,
            pattern_size: 0,
            steps: vec![source(CHANNEL_SELECT, texture(2), vec![])],
            embedded: vec![],
        };
        assert_eq!(atlas_size(&recipe, &images, None).unwrap(), [4, 2]);
        assert_eq!(atlas_size(&recipe, &images, Some([6, 3])).unwrap(), [6, 3]);
        recipe.steps.push(source(
            DRAW_IMAGE,
            texture(1),
            vec![property(SOURCE_BLEND, 8), property(DESTINATION_BLEND, 2)],
        ));
        assert_eq!(atlas_size(&recipe, &images, Some([6, 3])).unwrap(), [8, 4]);
        recipe.steps.clear();
        assert!(atlas_size(&recipe, &images, None).is_err());
    }

    #[test]
    fn partial_destination_clips_the_draw_and_uses_local_uv() {
        let mut target = Raster {
            size: [4, 1],
            data: vec![0; 16],
        };
        let area = Area {
            bounds: [0.25, 0., 0.75, 1.],
            mask: None,
        };
        area.draw(&mut target, 1, (1, 0), |_, uv| [uv[0], 0., 0., 1.])
            .unwrap();
        assert_eq!(
            target.data,
            [0, 0, 0, 0, 64, 0, 0, 0, 191, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn a_biased_mask_keeps_unselected_pixels_intact() {
        let mut target = Raster {
            size: [2, 1],
            data: vec![10; 8],
        };
        let mask = Raster {
            size: [2, 1],
            data: vec![0, 0, 0, 0, 0, 255, 0, 0],
        };
        let area = Area {
            bounds: FULL_RECT,
            mask: Some((&mask, [0., 1., 0., 0.], -0.5)),
        };
        area.draw(&mut target, 15, (1, 0), |_, _| [1.; 4]).unwrap();
        assert_eq!(target.data, [10, 10, 10, 10, 255, 255, 255, 255]);
    }

    #[test]
    fn compact_program_uses_native_target_channel_and_fabric_defaults() {
        use oh_formats::character_materials::{EmbeddedRecipe, PropertyReference, StepParameter};

        let fabric_key = Tgi {
            type_id: 0x0341_acc9,
            group: 0,
            instance: 1,
        };
        let image_key = Tgi {
            type_id: 0x00b2_d882,
            group: 0,
            instance: 2,
        };
        let fill = |color| StepParameter {
            property: 0xb017_48da,
            encoding: 7,
            value: u32::to_le_bytes(color).to_vec(),
        };
        let recipe = |steps| Recipe {
            version: 8,
            pattern_size: 0,
            part_type: 4,
            steps,
            embedded: Vec::new(),
        };
        let mut program = recipe(vec![
            Step {
                id: Some(SET_TARGET),
                references: Vec::new(),
                parameters: Vec::new(),
            },
            Step {
                id: Some(DRAW_FABRIC),
                references: vec![PropertyReference {
                    property: 0xdcff_6d7b,
                    key: Some(fabric_key),
                }],
                parameters: Vec::new(),
            },
            Step {
                id: Some(CHANNEL_SELECT),
                references: vec![PropertyReference {
                    property: IMAGE_KEY,
                    key: Some(image_key),
                }],
                parameters: vec![StepParameter {
                    property: 0xb07b_3b93,
                    encoding: 7,
                    value: 8_u32.to_le_bytes().to_vec(),
                }],
            },
        ]);
        program.embedded.push(EmbeddedRecipe {
            key: Some(fabric_key),
            recipe: recipe(vec![Step {
                id: Some(COLOR_FILL),
                references: Vec::new(),
                parameters: vec![fill(0xff_aa_55_00)],
            }]),
        });
        let images = BTreeMap::from([(
            image_key,
            Raster {
                size: [1, 1],
                data: vec![128, 0, 0, 255],
            },
        )]);
        assert_eq!(
            execute(&program, [1, 1], &images, 256).unwrap().data,
            [170, 85, 0, 128]
        );
        program.steps.push(Step {
            id: Some(COLOR_FILL),
            references: Vec::new(),
            parameters: Vec::new(),
        });
        assert_eq!(
            execute(&program, [1, 1], &images, 256).unwrap().data,
            [0, 0, 0, 0]
        );
    }

    /// The map of the reflection of a car selects a channel of what it has drawn.
    #[test]
    fn a_channel_can_be_selected_from_the_other_target() {
        use oh_formats::character_materials::StepParameter;
        let step = |id, values: &[(u32, u32)]| Step {
            id: Some(id),
            references: Vec::new(),
            parameters: values
                .iter()
                .map(|&(property, value)| StepParameter {
                    property,
                    encoding: 7,
                    value: value.to_le_bytes().to_vec(),
                })
                .collect(),
        };
        let recipe = |source| Recipe {
            version: 8,
            pattern_size: 0,
            part_type: 4,
            steps: vec![
                step(SET_TARGET, &[(0xa2c9_1332, 0x021e_9cd4)]),
                step(COLOR_FILL, &[(0xb017_48da, 0xff_80_00_00)]),
                step(SET_TARGET, &[]),
                step(COLOR_FILL, &[(0xb017_48da, 0xff_0a_14_1e)]),
                step(CHANNEL_SELECT, &[(0x8a70_06db, source), (0xb07b_3b93, 8)]),
            ],
            embedded: Vec::new(),
        };
        let images = BTreeMap::new();
        let image = execute(&recipe(0x021e_9cd5), [1, 1], &images, 256).unwrap();
        assert_eq!(image.data, [10, 20, 30, 128]);
        // A target cannot be drawn on itself.
        assert!(execute(&recipe(0x021e_9cd3), [1, 1], &images, 256).is_err());
    }

    /// So end the recipes of most maps of a reflection: the selected channel
    /// fills the colors, and a picture multiplies them.
    #[test]
    fn a_selected_channel_fills_the_colors_for_the_next_step() {
        use oh_formats::character_materials::{PropertyReference, StepParameter};
        let key = Tgi {
            type_id: 0x00b2_d882,
            group: 0,
            instance: 1,
        };
        let step = |id, values: &[(u32, u32)]| Step {
            id: Some(id),
            references: vec![PropertyReference {
                property: IMAGE_KEY,
                key: Some(key),
            }],
            parameters: values
                .iter()
                .map(|&(property, value)| StepParameter {
                    property,
                    encoding: 7,
                    value: value.to_le_bytes().to_vec(),
                })
                .collect(),
        };
        let mut recipe = Recipe {
            version: 8,
            pattern_size: 0,
            part_type: 4,
            steps: vec![
                step(COLOR_FILL, &[(0xb017_48da, 0x28_0a_14_1e)]),
                step(CHANNEL_SELECT, &[(0xb07b_3b93, 7)]),
            ],
            embedded: Vec::new(),
        };
        let picture = Raster {
            size: [1, 1],
            data: vec![128, 255, 0, 64],
        };
        let images = BTreeMap::from([(key, picture)]);
        let draw = |recipe: &Recipe| execute(recipe, [1, 1], &images, 256).unwrap().data;
        assert_eq!(draw(&recipe), [128, 128, 128, 40]);
        // The source times what is drawn.
        let multiply = [
            (0xb07b_3b93, 7),
            (0xfbf3_10c7, 1),
            (SOURCE_BLEND, 8),
            (DESTINATION_BLEND, 0),
        ];
        let mut multiplied = step(DRAW_IMAGE, &multiply);
        multiplied.parameters[1].value = vec![1];
        recipe.steps.push(multiplied);
        assert_eq!(draw(&recipe), [64, 128, 0, 40]);
    }

    #[test]
    fn fabric_uses_selected_alpha_and_multiplier_preserves_alpha() {
        let mut image = Raster {
            size: [1, 1],
            data: vec![0, 0, 200, 128],
        };
        let area = Area {
            bounds: FULL_RECT,
            mask: None,
        };
        area.draw(&mut image, 7, (6, 7), |_, _| [0.8, 0., 0., 1.])
            .unwrap();
        assert_eq!(image.data, [102, 0, 100, 128]);
        area.draw(&mut image, 7, (8, 2), |_, _| [0.25, 1., 1., 0.])
            .unwrap();
        assert_eq!(image.data, [51, 0, 200, 128]);
    }

    fn plain_sample(image: &Raster, at: [f32; 2], repeat: bool, filtered: bool) -> [f32; 4] {
        let taps: [_; 2] = std::array::from_fn(|i| {
            let size = image.size[i] as i32;
            let u = if repeat {
                at[i].rem_euclid(1.)
            } else {
                at[i].clamp(0., 1.)
            };
            let texel = u * size as f32;
            let at = if filtered { texel - 0.5 } else { texel.floor() };
            let index = |x: i32| {
                (if repeat {
                    x.rem_euclid(size)
                } else {
                    x.clamp(0, size - 1)
                }) as usize
            };
            let lower = at.floor();
            (index(lower as i32), index(lower as i32 + 1), at - lower)
        });
        let [(x, next_x, u), (y, next_y, v)] = taps;
        std::array::from_fn(|channel| {
            let texel = |x, y| {
                let start = (y * image.size[0] as usize + x) * 4;
                f32::from(image.data[start + channel]) / 255.
            };
            let top = texel(x, y) * (1. - u) + texel(next_x, y) * u;
            let bottom = texel(x, next_y) * (1. - u) + texel(next_x, next_y) * u;
            top * (1. - v) + bottom * v
        })
    }

    /// Every pixel on its own, as the shader does it: the reference for the
    /// texels and the blending the renderer prepares per row and column.
    fn pixel_by_pixel(
        image: &Raster,
        target: &mut Raster,
        [bounds, rect]: [[f32; 4]; 2],
        (repeat, filtered): (bool, bool),
        modes: [u32; 2],
        (turn, mask): (f32, Option<(&Raster, f32)>),
    ) {
        let [width, height] = target.size;
        for (index, pixel) in target.data.chunks_exact_mut(4).enumerate() {
            let point = [
                ((index as u32 % width) as f32 + 0.5) / width as f32,
                ((index as u32 / width) as f32 + 0.5) / height as f32,
            ];
            let uv: [f32; 2] =
                std::array::from_fn(|i| (point[i] - bounds[i]) / (bounds[i + 2] - bounds[i]));
            if uv.iter().any(|u| !(0.0..1.0).contains(u)) {
                continue;
            }
            // The mask covers the target, whatever part of it is drawn to.
            if let Some((mask, bias)) = mask {
                if plain_sample(mask, point, false, true)[1] + bias < 0. {
                    continue;
                }
            }
            let (sin, cos) = turn.sin_cos();
            let [x, y] = uv.map(|u| u - 0.5);
            let turned = [0.5 + x * cos + y * sin, 0.5 + y * cos - x * sin];
            let place = std::array::from_fn(|i| rect[i] + turned[i] * (rect[i + 2] - rect[i]));
            let source = plain_sample(image, place, repeat, filtered);
            let old = [0, 1, 2, 3].map(|channel| f32::from(pixel[channel]) / 255.);
            for channel in 0..4 {
                let factors = [
                    0.,
                    1.,
                    source[channel],
                    1. - source[channel],
                    source[3],
                    1. - source[3],
                    old[3],
                    1. - old[3],
                    old[channel],
                    1. - old[channel],
                    if channel == 3 {
                        1.
                    } else {
                        source[3].min(1. - old[3])
                    },
                ];
                let [new, kept] = modes.map(|mode| factors[mode as usize]);
                let mixed = source[channel] * new + old[channel] * kept;
                pixel[channel] = (mixed.clamp(0., 1.) * 255.).round() as u8;
            }
        }
    }

    #[test]
    fn prepared_texels_and_blending_match_the_pixel_by_pixel_reference() {
        use oh_formats::character_materials::{PropertyReference, StepParameter};
        let noise = |size: [u32; 2], seed: u32| Raster {
            size,
            data: (0..size[0] * size[1] * 4)
                .map(|i| ((i + seed).wrapping_mul(2_654_435_761) >> 24) as u8)
                .collect(),
        };
        let key = |instance| Tgi {
            type_id: 0x00b2_d882,
            group: 0,
            instance,
        };
        let placements = [
            [FULL_RECT, FULL_RECT],
            [[0.1, 0.25, 0.8, 0.9], [0.3, -0.7, 2.6, 1.9]],
            [[0., 0., 1., 0.5], [1., 0., 0., 1.]],
        ];
        let mut compared = 0;
        let shapes = [
            ([16, 8], 0., false),
            ([5, 7], 0., true),
            ([5, 7], 0.7, false),
            ([5, 7], -2., true),
        ];
        for (extent, turn, masked) in shapes {
            for size in [[16, 8], [5, 7], [1, 1], [32, 32]] {
                for [bounds, rect] in placements {
                    for (repeat, filtered) in
                        [(true, true), (true, false), (false, true), (false, false)]
                    {
                        for modes in (0..121_u32).map(|i| [i / 11, i % 11]) {
                            let parameter = |property, value: &[u8]| StepParameter {
                                property,
                                encoding: 0,
                                value: value.to_vec(),
                            };
                            let bias = if masked { -0.5_f32 } else { 0. };
                            let floats = |values: [f32; 4]| values.map(f32::to_le_bytes).concat();
                            let step = |instance, parameters| Step {
                                id: Some(DRAW_IMAGE),
                                parameters,
                                references: [(IMAGE_KEY, instance), (MASK_KEY, 3)]
                                    .map(|(property, instance)| PropertyReference {
                                        property,
                                        key: Some(key(instance)),
                                    })
                                    .into(),
                            };
                            let recipe = Recipe {
                                version: 8,
                                part_type: 4,
                                pattern_size: 0,
                                embedded: vec![],
                                steps: vec![
                                    step(1, vec![]),
                                    step(
                                        2,
                                        vec![
                                            parameter(0xe1d6_d01f, &floats(bounds)),
                                            parameter(0xa3aa_fc98, &floats(rect)),
                                            parameter(0x655f_d973, &[u8::from(!repeat)]),
                                            parameter(0xe27f_e962, &[u8::from(filtered)]),
                                            parameter(0xfbf3_10c7, &[1]),
                                            parameter(SOURCE_BLEND, &modes[0].to_le_bytes()),
                                            parameter(DESTINATION_BLEND, &modes[1].to_le_bytes()),
                                            parameter(0x49f9_96db, &f32::to_le_bytes(turn)),
                                            parameter(MASK_SELECT, &floats([0., 1., 0., 0.])),
                                            parameter(MASK_BIAS, &f32::to_le_bytes(bias)),
                                        ],
                                    ),
                                ],
                            };
                            let mut expected = noise(extent, 7);
                            let images = BTreeMap::from([
                                (key(1), noise(extent, 7)),
                                (key(2), noise(size, 99)),
                                (key(3), noise([3, 4], 5)),
                            ]);
                            pixel_by_pixel(
                                &images[&key(2)],
                                &mut expected,
                                [bounds, rect],
                                (repeat, filtered),
                                modes,
                                (turn, masked.then(|| (&images[&key(3)], bias))),
                            );
                            let drawn = execute(&recipe, extent, &images, 256).unwrap();
                            assert!(
                            drawn.data == expected.data,
                            "{extent:?} {turn} {masked} {size:?} {bounds:?} {rect:?} {repeat} {filtered} {modes:?}"
                        );
                            compared += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(compared, 4 * 4 * 3 * 4 * 121);
    }

    #[test]
    fn quantize_rounds_like_the_library() {
        let halves = (0..=510).map(|i| i as f32 / 510.);
        for value in halves.flat_map(|x| [x, x * 0.999_999_94, x * 1.000_000_1]) {
            let expected = (value.clamp(0., 1.) * 255.).round() as u8;
            assert_eq!(quantize(value), expected, "{value}");
        }
        assert_eq!([f32::NAN, -1., 2.].map(quantize), [0, 0, 255]);
    }
}
