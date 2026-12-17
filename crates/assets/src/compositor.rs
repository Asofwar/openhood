//! CPU renderer shared by saved material previews and live design mode.
//! All raster data is tightly packed straight-alpha RGBA8.

use anyhow::{bail, ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::character_materials::{HsvVolume, Recipe, Step};
use std::collections::BTreeMap;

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
        let rect = vector(step, 0xa3aa_fc98).unwrap_or(FULL_RECT);
        ensure!(
            rect.iter().all(|x| x.is_finite()),
            "invalid TXTC source rectangle"
        );
        let filtered = byte(step, 0xe27f_e962) != Some(0);
        let wrap = id == DRAW_FABRIC || byte(step, 0x655f_d973) == Some(0);
        let sample_image = |image: &Raster, [u, v]: [f32; 2]| {
            let (x, y) = (u - 0.5, v - 0.5);
            let rotated = [0.5 + x * cos + y * sin, 0.5 + y * cos - x * sin];
            let position = std::array::from_fn(|i| rect[i] + rotated[i] * (rect[i + 2] - rect[i]));
            sample(image, position, wrap, filtered)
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
                area.draw(target, writes, blend, |_| [r, g, b, a].map(normalize))?;
            }
            CHANNEL_SELECT | REMAPPED_CHANNEL_SELECT => {
                let image = source()?;
                let channels = vector(step, 0xd0e6_9002).unwrap_or([1., 0., 0., 0.]);
                ensure!(
                    channels.into_iter().all(|x| x.is_finite()),
                    "invalid TXTC channels"
                );
                area.draw(target, writes, blend, |uv| {
                    let alpha: f32 = sample_image(image, uv)
                        .into_iter()
                        .zip(channels)
                        .map(|(a, b)| a * b)
                        .sum();
                    [0., 0., 0., alpha]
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
                area.draw(target, writes, blend, |uv| sample_image(&image, uv))?;
            }
            DRAW_IMAGE => {
                let image = match word(step, 0x8a70_06db) {
                    None => source()?,
                    Some(0x021e_9cd3) if use_secondary => alternate,
                    Some(0x021e_9cd5) if !use_secondary => alternate,
                    _ => bail!("unsupported TXTC image source target"),
                };
                area.draw(target, writes, blend, |uv| sample_image(image, uv))?;
            }
            HSV_TO_RGB => {
                let image = source()?;
                let [h, s, v, _] = vector(step, 0xb67c_2ef8).unwrap_or([0.; 4]);
                ensure!(
                    [h, s, v].into_iter().all(f32::is_finite),
                    "invalid TXTC HSV shift"
                );
                let volume = HsvVolume::new([h, s, v]);
                area.draw(target, writes, blend, |uv| {
                    let [r, g, b, a] = sample_image(image, uv);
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

    fn uv(&self, point: [f32; 2]) -> Option<[f32; 2]> {
        let mut uv = point;
        if self.bounds != FULL_RECT {
            for i in 0..2 {
                let axis = self.bounds[i + 2] - self.bounds[i];
                if axis == 0. {
                    return None;
                }
                uv[i] = (point[i] - self.bounds[i]) / axis;
                if !(0.0..1.0).contains(&uv[i]) {
                    return None;
                }
            }
        }
        if let Some((mask, select, bias)) = self.mask {
            let coverage = sample(mask, point, false, true)
                .into_iter()
                .zip(select)
                .map(|(x, y)| x * y)
                .sum::<f32>();
            if coverage + bias < 0.0 {
                return None;
            }
        }
        Some(uv)
    }

    fn draw(
        &self,
        target: &mut Raster,
        writes: u32,
        (source_blend, target_blend): (u32, u32),
        mut evaluate: impl FnMut([f32; 2]) -> [f32; 4],
    ) -> Result<()> {
        ensure!(
            writes & !15 == 0 && source_blend <= 10 && target_blend <= 10,
            "unsupported TXTC write or blend mode"
        );
        let [width, height] = target.size.map(|size| size as usize);
        for (index, pixel) in target.data.chunks_exact_mut(4).enumerate() {
            let Some(uv) = self.uv([
                ((index % width) as f32 + 0.5) / width as f32,
                ((index / width) as f32 + 0.5) / height as f32,
            ]) else {
                continue;
            };
            let source = evaluate(uv);
            let old = [pixel[0], pixel[1], pixel[2], pixel[3]].map(normalize);
            for (channel, value) in pixel
                .iter_mut()
                .enumerate()
                .filter(|(channel, _)| writes & (1 << channel) != 0)
            {
                let factor = |mode| match mode {
                    0 => 0.,
                    1 => 1.,
                    2 => source[channel],
                    3 => 1. - source[channel],
                    4 => source[3],
                    5 => 1. - source[3],
                    6 => old[3],
                    7 => 1. - old[3],
                    8 => old[channel],
                    9 => 1. - old[channel],
                    10 if channel == 3 => 1.,
                    10 => source[3].min(1. - old[3]),
                    _ => unreachable!(),
                };
                *value = ((source[channel] * factor(source_blend)
                    + old[channel] * factor(target_blend))
                .clamp(0., 1.)
                    * 255.)
                    .round() as u8;
            }
        }
        Ok(())
    }
}

fn sample(texture: &Raster, uv: [f32; 2], repeat: bool, filtered: bool) -> [f32; 4] {
    let [width, height] = texture.size;
    let axis = |u: f32, size: u32| {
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
        (
            coordinate(lower as i32),
            coordinate(lower as i32 + 1),
            position - lower,
        )
    };
    let (x, next_x, u) = axis(uv[0], width);
    let (y, next_y, v) = axis(uv[1], height);
    let texel = |x, y, channel| normalize(texture.data[y * width as usize * 4 + x * 4 + channel]);
    std::array::from_fn(|channel| {
        let top = texel(x, y, channel) * (1. - u) + texel(next_x, y, channel) * u;
        let bottom = texel(x, next_y, channel) * (1. - u) + texel(next_x, next_y, channel) * u;
        top * (1. - v) + bottom * v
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
        area.draw(&mut target, 1, (1, 0), |uv| [uv[0], 0., 0., 1.])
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
        area.draw(&mut target, 15, (1, 0), |_| [1.; 4]).unwrap();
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
        area.draw(&mut image, 7, (6, 7), |_| [0.8, 0., 0., 1.])
            .unwrap();
        assert_eq!(image.data, [102, 0, 100, 128]);
        area.draw(&mut image, 7, (8, 2), |_| [0.25, 1., 1., 0.])
            .unwrap();
        assert_eq!(image.data, [51, 0, 200, 128]);
    }
}
