//! Capture the selected model with its current material. The model and
//! camera are shared by the two image sizes requested for a design package.

use super::{editor, materials::Texture};
use crate::{
    thumbnail_manager::{group_portrait, pregeneration},
    windows,
};
use oh_assets::compositor::Raster;
use oh_dbpf::Tgi;
use oh_formats::types;
use std::sync::Arc;

type Images = Vec<(u32, Vec<u8>)>;

fn targets(source: Tgi) -> impl Iterator<Item = (u32, [u32; 2])> {
    let mut previous = None;
    [3, 1].into_iter().filter_map(move |size| {
        let (key, extent) = windows::portrait_target(source, 0, size, 0, 0, 0)?;
        // Both foundation sizes use the same package resource. Keep the
        // larger image, which is the first request made by the exporter.
        if previous.replace(key) == Some(key) {
            return None;
        }
        Some((key.type_id, extent))
    })
}

fn object(source: Tgi, image: Raster) -> Images {
    let Some(scene) = pregeneration::design_scene(source, image) else {
        return Vec::new();
    };
    targets(source)
        .filter_map(|(kind, extent)| Some((kind, group_portrait::render(&scene, extent, 1)?)))
        .collect()
}

pub(super) struct Request {
    source: Tgi,
    texture: Arc<Texture>,
}

impl Request {
    pub(super) fn new(source: Tgi, texture: Arc<Texture>) -> Self {
        Self { source, texture }
    }

    pub(super) fn draw(self) {
        let image = Raster {
            size: self.texture.raster.size,
            data: self.texture.raster.data.clone(),
        };
        let images = object(self.source, image);
        let mut state = editor();
        if state.exporting != Some(self.texture.key) {
            return;
        }
        state.exporting = None;
        if state.selection.is_some_and(|s| s.key == self.source)
            && state
                .built
                .get(&super::DIFFUSE)
                .is_some_and(|t| t.key == self.texture.key)
        {
            state.exports = images;
        }
    }
}

/// Sharing can also be invoked directly from the preset catalog. In that
/// case the supplied XML is the only authoritative source of the design.
pub(crate) fn export_images(product: Tgi, xml: &[u16]) -> Images {
    let xml = xml.strip_suffix(&[0]).unwrap_or(xml);
    if product.type_id == types::CASP {
        return targets(product)
            .filter_map(|(kind, extent)| {
                Some((
                    kind,
                    windows::image_services::render_cas_design(product, xml, extent)?,
                ))
            })
            .collect();
    }
    {
        let state = editor();
        if state.selection.is_some_and(|s| s.key == product) && !state.exports.is_empty() {
            return state.exports.clone();
        }
    }
    super::preset_raster(xml, None)
        .map(|image| object(product, image))
        .unwrap_or_default()
}
