use anyhow::{ensure, Context, Result};
use oh_assets::compositor::{self, Raster};
use oh_formats::character_materials::{parse_recipe, Recipe};
use oh_render::preview::{PixelLayout, PreparedTexture};
use oh_vfs::Vfs;

use super::{decode_image, TextureOptions};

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
    let output = compositor::compose(recipe, None, options.max_dimension, |key| {
        let resource = vfs
            .find(&key)
            .with_context(|| format!("missing TXTC image {key}"))?;
        let image = decode_image(&vfs.read(&resource)?, options)
            .with_context(|| format!("decode TXTC image {key}"))?;
        ensure!(
            image.layout == PixelLayout::Rgba8 && image.row_pitch == image.size[0] * 4,
            "invalid TXTC raster layout"
        );
        Ok(Raster {
            size: image.size,
            data: image.data,
        })
    })?;
    Ok(PreparedTexture {
        size: output.size,
        data: output.data,
        row_pitch: output.size[0] * 4,
        layout: PixelLayout::Rgba8,
    })
}
