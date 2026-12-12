use std::collections::BTreeMap;

use anyhow::{bail, ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::character_materials::{parse_recipe, Recipe, Step};
use oh_render::{
    character_material::HsvVolume,
    preview::{PixelLayout, PreparedTexture},
};
use oh_vfs::Vfs;

use super::{decode_image, TextureOptions};

const DRAW_FABRIC: u32 = 0x0342_10a5;
const CHANNEL_SELECT: u32 = 0x1e36_3b9b;
const COLOR_FILL: u32 = 0x9cd1_269d;
const DRAW_IMAGE: u32 = 0xa152_00b1;
const SET_TARGET: u32 = 0xd6bd_8695;
const HSV_TO_RGB: u32 = 0xdc09_84b9;

const IMAGE_KEY: u32 = 0xf6cc_8471;
const SOURCE_BLEND: u32 = 0xe055_ee36;
const DESTINATION_BLEND: u32 = 0x048f_7567;
const FULL_RECT: [f32; 4] = [0., 0., 1., 1.];

pub(super) fn compose(vfs: &Vfs, bytes: &[u8], options: TextureOptions) -> Result<PreparedTexture> {
    compose_program(vfs, &parse_recipe(bytes)?, options)
}

pub(crate) fn compose_program(
    vfs: &Vfs,
    recipe: &Recipe,
    options: TextureOptions,
) -> Result<PreparedTexture> {
    ensure!(
        recipe.part_type == 4 && recipe.pattern_size == 0,
        "unsupported object TXTC preset"
    );
    let options = TextureOptions {
        bc: false,
        max_dimension: options.max_dimension.min(2048),
    };
    let mut images = BTreeMap::new();
    collect_images(recipe, &mut images, |key| {
        let resource = vfs
            .get(&key)
            .with_context(|| format!("missing TXTC image {key}"))?;
        decode_image(&vfs.read(&resource)?, options)
            .with_context(|| format!("decode TXTC image {key}"))
    })?;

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
    let size = sizes
        .next()
        .context("missing object TXTC multiplier atlas")?;
    ensure!(
        sizes.all(|other| other == size),
        "conflicting object TXTC atlas sizes"
    );
    execute(recipe, size, &images, options.max_dimension)
}

fn collect_images(
    recipe: &Recipe,
    images: &mut BTreeMap<Tgi, PreparedTexture>,
    load: impl Fn(Tgi) -> Result<PreparedTexture> + Copy,
) -> Result<()> {
    for key in recipe
        .steps
        .iter()
        .filter_map(|step| reference(step, IMAGE_KEY))
    {
        if let std::collections::btree_map::Entry::Vacant(entry) = images.entry(key) {
            entry.insert(load(key)?);
        }
    }
    for embedded in &recipe.embedded {
        collect_images(&embedded.recipe, images, load)?;
    }
    Ok(())
}

fn execute(
    recipe: &Recipe,
    [width, height]: [u32; 2],
    images: &BTreeMap<Tgi, PreparedTexture>,
    limit: u32,
) -> Result<PreparedTexture> {
    ensure!(
        width != 0 && height != 0 && width.max(height) <= limit,
        "invalid TXTC target dimensions"
    );
    let target = || PreparedTexture {
        size: [width, height],
        row_pitch: width * 4,
        layout: PixelLayout::Rgba8,
        data: vec![0; (width * height * 4) as usize],
    };
    let mut primary = target();
    let mut secondary = target();
    let mut use_secondary = false;
    for step in &recipe.steps {
        let id = step.id.context("missing TXTC operation")?;
        ensure!(
            vector(step, 0xe1d6_d01f).unwrap_or(FULL_RECT) == FULL_RECT,
            "unsupported TXTC destination rectangle"
        );
        ensure!(
            word(step, 0x49f9_96db).unwrap_or(0) == 0,
            "unsupported TXTC rotation"
        );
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
        let filtered = byte(step, 0xe27f_e962) == Some(1);
        let sample_image = |image: &PreparedTexture, uv: [f32; 2]| {
            sample(
                image,
                [rect[0] + uv[0] * rect[2], rect[1] + uv[1] * rect[3]],
                id == DRAW_FABRIC,
                filtered,
            )
        };
        let blend = if byte(step, 0xfbf3_10c7) == Some(1) {
            (
                word(step, SOURCE_BLEND).context("missing source blend")?,
                word(step, DESTINATION_BLEND).context("missing destination blend")?,
            )
        } else {
            (1, 0)
        };
        let writes = word(step, 0xb07b_3b93).unwrap_or(15);
        match id {
            COLOR_FILL => {
                let [b, g, r, a] = word(step, 0xb017_48da).unwrap_or(0).to_le_bytes();
                draw(target, writes, blend, |_| [r, g, b, a].map(normalize))?;
            }
            CHANNEL_SELECT => {
                let image = source()?;
                let channels = vector(step, 0xd0e6_9002).unwrap_or([1., 0., 0., 0.]);
                ensure!(
                    channels.into_iter().all(|x| x.is_finite()),
                    "invalid TXTC channels"
                );
                draw(target, writes, blend, |uv| {
                    let alpha = sample_image(image, uv)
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
                let image = execute(&fabric.recipe, size, images, limit)?;
                draw(target, writes, blend, |uv| sample_image(&image, uv))?;
            }
            DRAW_IMAGE => {
                let image = match word(step, 0x8a70_06db) {
                    None => source()?,
                    Some(0x021e_9cd3) if use_secondary => alternate,
                    Some(0x021e_9cd5) if !use_secondary => alternate,
                    _ => bail!("unsupported TXTC image source target"),
                };
                draw(target, writes, blend, |uv| sample_image(image, uv))?;
            }
            HSV_TO_RGB => {
                let image = source()?;
                let [h, s, v, _] = vector(step, 0xb67c_2ef8).context("missing TXTC HSV shift")?;
                ensure!(
                    [h, s, v].into_iter().all(f32::is_finite),
                    "invalid TXTC HSV shift"
                );
                let volume = HsvVolume::new([h, s, v]);
                draw(target, writes, blend, |uv| {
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
    let (components, remainder) = parameter(step, property)?.as_chunks::<4>();
    if !remainder.is_empty() {
        return None;
    }
    Some(
        <[[u8; 4]; 4]>::try_from(components)
            .ok()?
            .map(f32::from_le_bytes),
    )
}

fn normalize(byte: u8) -> f32 {
    f32::from(byte) / 255.
}

fn draw(
    target: &mut PreparedTexture,
    writes: u32,
    (source_blend, target_blend): (u32, u32),
    mut evaluate: impl FnMut([f32; 2]) -> [f32; 4],
) -> Result<()> {
    ensure!(
        writes & !15 == 0 && source_blend <= 9 && target_blend <= 9,
        "unsupported TXTC write or blend mode"
    );
    let [width, height] = target.size.map(|size| size as usize);
    for (index, pixel) in target.data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let source = evaluate([
            ((index % width) as f32 + 0.5) / width as f32,
            ((index / width) as f32 + 0.5) / height as f32,
        ]);
        let old = pixel.map(normalize);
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

fn sample(texture: &PreparedTexture, uv: [f32; 2], repeat: bool, filtered: bool) -> [f32; 4] {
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
    let texel =
        |x, y, channel| normalize(texture.data[y * texture.row_pitch as usize + x * 4 + channel]);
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
            PreparedTexture {
                size: [1, 1],
                row_pitch: 4,
                layout: PixelLayout::Rgba8,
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
        let mut image = PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![0, 0, 200, 128],
        };
        draw(&mut image, 7, (6, 7), |_| [0.8, 0., 0., 1.]).unwrap();
        assert_eq!(image.data, [102, 0, 100, 128]);
        draw(&mut image, 7, (8, 2), |_| [0.25, 1., 1., 0.]).unwrap();
        assert_eq!(image.data, [51, 0, 200, 128]);
    }
}
