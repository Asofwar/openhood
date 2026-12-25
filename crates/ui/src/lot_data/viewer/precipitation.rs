//! Falling rain, hail and snow of the open lot. The model is loaded when rain begins and
//! released with its cells when it ends.
use anyhow::{Context, Result};
use oh_assets::{AssetServer, AssetState, Handle};
use oh_dbpf::Tgi;
use oh_render::preview::{
    wgpu, CameraView, GpuMesh, PrecipitationDraw, PreviewRenderer, StaticBatch,
};
use oh_world::precipitation::{Cells, Precipitation};

use super::{
    super::objects::{LotObjects, ObjectFrame, ObjectImage, ObjectModel},
    BuildingView, RoofVisibility, Structures,
};

/// Half the width of the sea in the cover, more than the map of it holds.
const SEA_REACH: f32 = 64.;

#[derive(Default)]
pub(super) struct Rain(Option<Falling>);

struct Falling {
    instance: u64,
    model: Model,
    cells: Cells,
    places: Vec<[f32; 3]>,
    parts: Vec<usize>,
    sheets: Vec<[[f32; 3]; 3]>,
}

enum Model {
    /// The model, then the color image and the optional ramp of each jet.
    Pending(Handle<ObjectModel>, Vec<(usize, Handle<ObjectImage>)>),
    Ready(Box<GpuMesh>),
    Failed,
}

/// Where the camera is, with heights in the frame of the scene.
pub(super) struct Surroundings<'a> {
    pub camera: &'a CameraView,
    pub ground: f32,
    pub sea: Option<f32>,
}

impl Rain {
    /// Prepares the rain of one live frame and returns whether any is drawn.
    pub(super) fn update(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        assets: &AssetServer,
        weather: &Precipitation,
        around: &Surroundings<'_>,
    ) -> Result<bool> {
        let Some(instance) = weather.model() else {
            self.0 = None;
            return Ok(false);
        };
        let falling = match self.0.take().filter(|held| held.instance == instance) {
            Some(held) => self.0.insert(held),
            None => self.0.insert(Falling {
                instance,
                model: Model::Pending(
                    assets.load(Tgi {
                        type_id: oh_formats::types::MODL,
                        group: 1,
                        instance,
                    }),
                    Vec::new(),
                ),
                cells: Cells::default(),
                places: Vec::new(),
                parts: Vec::new(),
                sheets: Vec::new(),
            }),
        };
        if let Err(error) = falling.model.poll((device, queue), preview, assets) {
            falling.model = Model::Failed;
            return Err(error.context(format!("precipitation model {instance:016X}")));
        }
        let eye = around.camera.eye();
        if !matches!(falling.model, Model::Ready(_)) || around.sea.is_some_and(|sea| eye[1] < sea) {
            return Ok(false);
        }
        let places = falling.cells.update(eye, around.ground, |bounds| {
            around.camera.aabb_visible(bounds)
        });
        falling.places.clear();
        falling.places.extend(places);
        Ok(true)
    }

    /// Finds what keeps the rain out of the lot: the whole building with its
    /// roof, whatever part of it the view opens, and the houses close by.
    pub(super) fn cover<'a>(
        &mut self,
        eye: [f32; 3],
        structures: Option<&'a (Structures, GpuMesh)>,
    ) -> Result<Option<&'a GpuMesh>> {
        let Some((falling, (structures, mesh))) = self.0.as_mut().zip(structures) else {
            return Ok(None);
        };
        structures.visible_parts(
            eye,
            BuildingView::Exterior,
            RoofVisibility::Always,
            &mut falling.parts,
        )?;
        Ok(Some(mesh))
    }

    /// Adds what is no building: trees, stairs, and the sea, for no drop shows
    /// below its surface.
    pub(super) fn cover_objects(
        &mut self,
        objects: &LotObjects,
        frame: &ObjectFrame,
        sea: Option<f32>,
        eye: [f32; 3],
    ) {
        let Some(falling) = &mut self.0 else {
            return;
        };
        falling.sheets.clear();
        objects.rain_sheets(frame, eye, &mut falling.sheets);
        if let Some(y) = sea {
            let [low, high] = [-SEA_REACH, SEA_REACH];
            let corners = [[low, low], [high, low], [high, high], [low, high]]
                .map(|[x, z]| [eye[0] + x, y, eye[2] + z]);
            falling
                .sheets
                .extend([[0, 1, 2], [0, 2, 3]].map(|side| side.map(|i| corners[i])));
        }
    }

    /// Visible parts of the building in the cover.
    pub(super) fn parts(&self) -> &[usize] {
        self.0.as_ref().map_or(&[], |falling| &falling.parts)
    }

    pub(super) fn draw<'a>(
        &'a self,
        weather: &Precipitation,
        cover: &'a [StaticBatch<'a>],
    ) -> Option<PrecipitationDraw<'a>> {
        let falling = self.0.as_ref()?;
        let Model::Ready(model) = &falling.model else {
            return None;
        };
        Some(PrecipitationDraw {
            model,
            places: &falling.places,
            layers: weather.layers(),
            seconds: weather.seconds,
            thinning: weather.thinning(),
            cover,
            sheets: &falling.sheets,
        })
    }

    /// Whether rain holds a model or waits for one.
    #[cfg(test)]
    pub(super) fn held(&self) -> bool {
        self.0.is_some()
    }

    #[cfg(test)]
    pub(super) fn sheets(&self) -> &[[[f32; 3]; 3]] {
        self.0.as_ref().map_or(&[], |falling| &falling.sheets)
    }

    #[cfg(test)]
    pub(super) fn waits(&self) -> bool {
        (self.0.as_ref()).is_some_and(|falling| matches!(falling.model, Model::Pending(..)))
    }
}

impl Model {
    /// Turns a loaded model into GPU buffers. It stays pending until every
    /// image has arrived.
    fn poll(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        assets: &AssetServer,
    ) -> Result<()> {
        let Self::Pending(handle, images) = self else {
            return Ok(());
        };
        let object = match handle.state() {
            AssetState::Loading => return Ok(()),
            AssetState::Failed(error) => anyhow::bail!("{error}"),
            AssetState::Ready(object) => object,
        };
        let lod = object
            .lods
            .first()
            .filter(|lod| !lod.particle_jets.is_empty())
            .context("the model has no precipitation stream")?;
        if images.is_empty() {
            for (index, jet) in lod.particle_jets.iter().enumerate() {
                let texture = jet.material.texture.context("missing drop texture")?;
                images.push((index * 2, assets.load(texture)));
                if let Some(ramp) = jet.material.ramp {
                    images.push((index * 2 + 1, assets.load(ramp)));
                }
            }
        }
        let mut parts = vec![None; lod.mesh.parts.len()];
        let mut ramps = vec![None; lod.particle_jets.len()];
        let mut uploads = Vec::with_capacity(images.len());
        for (slot, image) in images.iter() {
            let image = match image.state() {
                AssetState::Loading => return Ok(()),
                AssetState::Failed(error) => anyhow::bail!("{error}"),
                AssetState::Ready(image) => image,
            };
            if slot % 2 == 0 {
                parts[lod.particle_jets[slot / 2].part] = Some(uploads.len());
            } else {
                ramps[slot / 2] = Some(uploads.len());
            }
            uploads.push(image);
        }
        let images: Vec<_> = uploads
            .iter()
            .map(|image| {
                let (data, levels) = image.frame(0);
                match levels {
                    Some(levels) => preview.upload_image_levels(device, queue, data, levels),
                    None => preview.upload_image(device, queue, data),
                }
            })
            .collect();
        let mut mesh = preview.upload(device, &lod.mesh, &preview.bind_images(&images), &parts)?;
        preview.set_mesh_particle_jets(device, &mut mesh, &lod.particle_jets, &ramps)?;
        *self = Self::Ready(Box::new(mesh));
        Ok(())
    }
}

#[cfg(test)]
mod tests;
