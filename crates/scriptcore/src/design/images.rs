//! CPU rendering and managed ownership of designer image objects.

use std::{collections::BTreeMap, io::Cursor, sync::Arc};

use anyhow::{ensure, Context, Result};
use image::{
    codecs::png::PngEncoder, ExtendedColorType, ImageEncoder, ImageFormat, ImageReader, Limits,
};
use oh_assets::compositor::{self, Raster};
use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{EmbeddedRecipe, PropertyReference, Recipe, StepParameter},
    texture, types,
};

use super::{fresh_key, read_data};
use crate::windows;

const DRAW_FABRIC: u32 = 0x0342_10a5;
const FABRIC: u32 = 0xdcff_6d7b;
const COLOR_FILL: u32 = 0x9cd1_269d;
const COLOR: u32 = 0xb017_48da;
const CHANNEL_SELECT: u32 = 0x1e36_3b9b;

pub(super) fn source(key: Tgi) -> Result<Raster> {
    let bytes = read_data(key).context("missing designer texture")?;
    if bytes.starts_with(b"DDS ") {
        let data = texture::parse(&bytes)?;
        let (w, h) = data
            .mips()
            .first()
            .context("missing base mip")?
            .dimensions();
        ensure!(w.max(h) <= 4096, "oversized designer DDS");
        return Ok(Raster {
            size: [w, h],
            data: data.to_rgba8(0)?,
        });
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    reader.limits(limits);
    let image = reader.decode()?.into_rgba8();
    Ok(Raster {
        size: [image.width(), image.height()],
        data: image.into_raw(),
    })
}

pub(super) fn render(recipe: &Recipe, size: Option<[u32; 2]>) -> Option<Raster> {
    if recipe.steps.is_empty() {
        return None;
    }
    compositor::compose(recipe, size, 2048, source).ok()
}

pub(super) fn png(image: &Raster) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            &image.data,
            image.size[0],
            image.size[1],
            ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(bytes)
}

/// One owning reference, independent of the reference held by a managed wrapper.
pub(super) struct Image(u32);

impl Drop for Image {
    fn drop(&mut self) {
        windows::destroy_image(self.0);
    }
}

impl Image {
    pub(super) fn new(bytes: Vec<u8>) -> Option<Self> {
        let handle = windows::composited_image(fresh_key(types::IMAG_PNG)?, bytes);
        (handle != 0).then_some(Self(handle))
    }

    pub(super) fn handle(&self) -> u32 {
        windows::retain_image(self.0)
    }

    fn publish(&self, bytes: Vec<u8>) -> bool {
        fresh_key(types::IMAG_PNG)
            .is_some_and(|key| windows::replace_composited_image(self.0, key, bytes))
    }
}

/// Transfer the first reference to the preset thumbnail cache.
pub(crate) fn preview(recipe: &Recipe, side: u32) -> u32 {
    let Some((key, bytes)) = fresh_key(types::IMAG_PNG)
        .zip(render(recipe, Some([side; 2])).and_then(|image| png(&image)))
    else {
        return 0;
    };
    windows::composited_image(key, bytes)
}

pub(crate) fn update_preview(handle: u32, recipe: &Recipe, side: u32) -> bool {
    let Some((key, bytes)) = fresh_key(types::IMAG_PNG)
        .zip(render(recipe, Some([side; 2])).and_then(|image| png(&image)))
    else {
        return false;
    };
    windows::replace_composited_image(handle, key, bytes)
}

fn bind_pattern(mut program: Recipe, fabric: Recipe, instance: u64) -> Option<Recipe> {
    let key = Tgi {
        type_id: types::TXTF,
        group: 0,
        instance,
    };
    let mut found = false;
    for step in &mut program.steps {
        if step.id != Some(DRAW_FABRIC) {
            continue;
        }
        step.references.retain(|r| r.property != FABRIC);
        step.references.push(PropertyReference {
            property: FABRIC,
            key: Some(key),
        });
        found = true;
    }
    if !found {
        return None;
    }
    program.embedded.retain(|entry| entry.key != Some(key));
    program.embedded.push(EmbeddedRecipe {
        key: Some(key),
        recipe: fabric,
    });
    Some(program)
}

/// Hair swatches paint four selected regions. Preserve the initial clear,
/// source masks, authored blending and final alpha pass.
fn bind_hair(mut program: Recipe, colors: [u32; 4]) -> Option<Recipe> {
    let mut index = 0;
    let mut selected = false;
    for step in &mut program.steps {
        if step.id == Some(COLOR_FILL) && selected {
            let color = *colors.get(index)?;
            step.parameters
                .retain(|parameter| parameter.property != COLOR);
            step.parameters.push(StepParameter {
                property: COLOR,
                encoding: 7,
                value: color.to_le_bytes().to_vec(),
            });
            index += 1;
        }
        selected = step.id == Some(CHANNEL_SELECT);
    }
    (index == colors.len()).then_some(program)
}

struct Request {
    image: Arc<Image>,
    program: Recipe,
    side: u32,
}

impl Request {
    fn publish(self) -> bool {
        render(&self.program, Some([self.side; 2]))
            .and_then(|image| png(&image))
            .is_some_and(|bytes| self.image.publish(bytes))
    }
}

#[derive(Default)]
pub(super) struct Swatches {
    small: BTreeMap<u64, Recipe>,
    large: BTreeMap<u64, Recipe>,
    pub(super) hair: Option<Recipe>,
    images: BTreeMap<u64, Arc<Image>>,
    hair_names: BTreeMap<[u32; 4], u64>,
    zoom: Option<Arc<Image>>,
    pending: BTreeMap<u64, Request>,
    pending_zoom: Option<Request>,
}

impl Swatches {
    pub(super) fn set(&mut self, id: u64, small: Option<Recipe>, large: Option<Recipe>) {
        self.small.remove(&id);
        self.large.remove(&id);
        if let Some(recipe) = small {
            self.small.insert(id, recipe);
        }
        if let Some(recipe) = large {
            self.large.insert(id, recipe);
        }
    }

    pub(super) fn clear_zoom(&mut self) {
        self.zoom = None;
        self.pending_zoom = None;
    }

    pub(super) fn zoom(&mut self, id: u64, name: u64, fabric: Option<Recipe>) {
        self.clear_zoom();
        let Some(program) = self
            .large
            .get(&id)
            .cloned()
            .zip(fabric)
            .and_then(|(base, fabric)| bind_pattern(base, fabric, name))
        else {
            return;
        };
        let Some(image) = Image::new(Vec::new()).map(Arc::new) else {
            return;
        };
        self.zoom = Some(image.clone());
        self.pending_zoom = Some(Request {
            image,
            program,
            side: 256,
        });
    }

    fn queue(&mut self, name: u64, program: Recipe, side: u32) -> u32 {
        let image = if let Some(image) = self.images.get(&name) {
            image.clone()
        } else {
            let Some(image) = Image::new(Vec::new()).map(Arc::new) else {
                return 0;
            };
            self.images.insert(name, image.clone());
            image
        };
        let handle = image.handle();
        self.pending.insert(
            name,
            Request {
                image,
                program,
                side,
            },
        );
        handle
    }

    pub(super) fn pattern(&mut self, id: u64, name: u64, fabric: Option<Recipe>) -> u32 {
        let Some(program) = self
            .small
            .get(&id)
            .cloned()
            .zip(fabric)
            .and_then(|(base, fabric)| bind_pattern(base, fabric, name))
        else {
            return self.images.get(&name).map_or(0, |image| image.handle());
        };
        self.queue(name, program, 64)
    }

    pub(super) fn hair(&mut self, name: u64, colors: [u32; 4]) -> u32 {
        self.hair_names.insert(colors, name);
        if let Some(image) = self.images.get(&name) {
            return image.handle();
        }
        let Some(program) = self.hair.clone().and_then(|r| bind_hair(r, colors)) else {
            return 0;
        };
        self.queue(name, program, 256)
    }

    pub(super) fn export(&self, source: Tgi, data: &[u8]) -> Option<(Tgi, Arc<[u8]>)> {
        let instance = match source.type_id {
            0x0632_61da | 0x3a65_af29 => *self.hair_names.get(&hair_channels(data)?)?,
            0x0632_6213 | 0x0632_61f0 => source.instance,
            _ => return None,
        };
        let image = self.zoom.as_ref().or_else(|| self.images.get(&instance))?;
        let key = Tgi {
            type_id: 0xfcea_b65b,
            group: 0,
            instance,
        };
        Some((key, windows::composited_png(image.0)?))
    }

    pub(super) fn pending(&self) -> bool {
        !self.pending.is_empty() || self.pending_zoom.is_some()
    }

    pub(super) fn process(&mut self) {
        if let Some(request) = self.pending_zoom.take() {
            if !request.publish() {
                self.clear_zoom();
            }
        }
        for (name, request) in std::mem::take(&mut self.pending) {
            if !request.publish() {
                self.images.remove(&name);
            }
        }
    }
}

// ColorInfo stores an unsigned short usage followed by an ARGB vector.
// An opaque override in the second group supersedes the base channel.
fn hair_channels(data: &[u8]) -> Option<[u32; 4]> {
    let count = u32::from_le_bytes(data.get(2..6)?.try_into().ok()?) as usize;
    let data = data.get(6..6 + count.checked_mul(4)?)?;
    let read = |i: usize| {
        data.get(i * 4..i * 4 + 4)
            .and_then(|raw| Some(u32::from_le_bytes(raw.try_into().ok()?)))
    };
    Some([0, 2, 3, 1].map(|i| {
        read(i + 4)
            .filter(|color| color >> 24 != 0)
            .or_else(|| read(i))
            .unwrap_or(0xff00_0000)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::character_materials::Step;

    #[test]
    fn exported_hair_matches_the_displayed_channels_and_active_overrides() {
        let mut bytes = 0u16.to_le_bytes().to_vec();
        bytes.extend(8u32.to_le_bytes());
        for word in [1u32, 2, 3, 4, 0, 0xff00_0005, 0x77, 0x8800_0006] {
            bytes.extend(word.to_le_bytes());
        }
        assert_eq!(
            hair_channels(&bytes),
            Some([1, 3, 0x8800_0006, 0xff00_0005])
        );
        bytes.pop();
        assert!(hair_channels(&bytes).is_none());
    }

    fn solid(color: u32) -> Recipe {
        Recipe {
            version: 8,
            pattern_size: 0,
            part_type: 4,
            steps: vec![Step {
                id: Some(COLOR_FILL),
                references: vec![],
                parameters: vec![StepParameter {
                    property: COLOR,
                    encoding: 7,
                    value: color.to_le_bytes().to_vec(),
                }],
            }],
            embedded: vec![],
        }
    }

    #[test]
    fn pattern_uses_the_supplied_fabric_and_png_preserves_alpha() {
        let mut mask = solid(0);
        mask.steps[0].id = Some(DRAW_FABRIC);
        let swatch = bind_pattern(mask, solid(0x8040_2001), 1 << 47).unwrap();
        let image = render(&swatch, Some([2, 2])).unwrap();
        let decoded = image::load_from_memory(&png(&image).unwrap())
            .unwrap()
            .into_rgba8();
        assert_eq!(decoded.as_raw(), &[64u8, 32, 1, 128].repeat(4));
    }
}
