//! Falling rain, hail and snow of the open lot. The model is loaded when rain begins and
//! released with its cells when it ends.
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use oh_assets::{AssetRef, AssetServer, AssetState, Handle};
use oh_dbpf::Tgi;
use oh_render::preview::{
    wgpu, CameraView, GpuMesh, PrecipitationDraw, PreviewRenderer, StaticBatch,
};
use oh_vfs::Vfs;
use oh_world::precipitation::{Cells, Precipitation};

use super::{
    super::installed::lot_pools::load_raindrops,
    super::objects::{LotObjects, ObjectFrame, ObjectImage, ObjectModel},
    BuildingView, RoofVisibility, Structures,
};

/// Half the width of the sea in the cover, more than the map of it holds.
const SEA_REACH: f32 = 64.;
/// The files of a lot that is just opened can leave no memory for the model.
/// They go once their objects are drawn, so a failed load is asked for again.
const RETRY: Duration = Duration::from_secs(1);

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
    Pending(Files),
    Ready(Box<GpuMesh>),
    /// The reason, and when to try again.
    Failed(String, Instant),
}

/// The requested model, then the color image and the optional ramp of each jet.
struct Files(Handle<ObjectModel>, Vec<(usize, Handle<ObjectImage>)>);

/// The files of a model that has arrived as a whole.
struct Loaded {
    object: AssetRef<ObjectModel>,
    images: Vec<AssetRef<ObjectImage>>,
    /// The image of each mesh part and the ramp of each jet.
    parts: Vec<Option<usize>>,
    ramps: Vec<Option<usize>>,
}

/// Where the camera is, with heights in the frame of the scene.
pub(super) struct Surroundings<'a> {
    pub camera: &'a CameraView,
    pub ground: f32,
    pub sea: Option<f32>,
}

/// The rings of drops on the water, or why there are none.
#[derive(Default)]
pub(super) struct Rings(Option<String>);

impl Rings {
    /// Moves the rings on by one frame of this many seconds.
    pub(super) fn update(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        vfs: &Vfs,
        weather: &Precipitation,
        seconds: f32,
    ) {
        if !weather.rings_water() {
            preview.dry_water(gpu);
            self.0 = None;
        } else if self.0.is_none() {
            let limit = gpu.0.limits().max_texture_dimension_2d;
            let drops = || load_raindrops(vfs, limit);
            let fall = (weather.strength, seconds);
            self.0 = (preview.rain_on_water(gpu, fall, drops))
                .err()
                .map(|error| format!("Rain: rings on the water: {error:#}"));
        }
    }

    pub(super) fn issue(&self) -> Option<String> {
        self.0.clone()
    }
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
    ) -> bool {
        let Some(instance) = weather.model() else {
            self.0 = None;
            return false;
        };
        let falling = match self.0.take().filter(|held| held.instance == instance) {
            Some(held) => self.0.insert(held),
            None => self.0.insert(Falling {
                instance,
                model: Model::Pending(Files::request(assets, instance)),
                cells: Cells::default(),
                places: Vec::new(),
                parts: Vec::new(),
                sheets: Vec::new(),
            }),
        };
        let now = Instant::now();
        if let Some(loaded) = falling.model.arrive(assets, instance, now) {
            falling.model = match loaded.upload((device, queue), preview) {
                Ok(mesh) => Model::Ready(Box::new(mesh)),
                Err(error) => Model::failed(&error, now),
            };
        }
        let eye = around.camera.eye();
        if !matches!(falling.model, Model::Ready(_)) || around.sea.is_some_and(|sea| eye[1] < sea) {
            return false;
        }
        let places = falling.cells.update(eye, around.ground, |bounds| {
            around.camera.aabb_visible(bounds)
        });
        falling.places.clear();
        falling.places.extend(places);
        true
    }

    /// Why nothing falls although the weather asks for it.
    pub(super) fn issue(&self) -> Option<String> {
        match self.0.as_ref()? {
            Falling {
                model: Model::Failed(error, _),
                instance,
                ..
            } => Some(format!(
                "Rain: precipitation model {instance:016X}: {error}"
            )),
            _ => None,
        }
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
    fn failed(error: &anyhow::Error, now: Instant) -> Self {
        Self::Failed(format!("{error:#}"), now + RETRY)
    }

    /// Gives the files once, when the last of them has arrived. A failure lets
    /// go of all of them, for only then the server loads them again.
    fn arrive(&mut self, assets: &AssetServer, instance: u64, now: Instant) -> Option<Loaded> {
        if matches!(self, Self::Failed(_, again) if *again <= now) {
            *self = Self::Pending(Files::request(assets, instance));
        }
        let Self::Pending(files) = self else {
            return None;
        };
        match files.poll(assets) {
            Ok(loaded) => loaded,
            Err(error) => {
                *self = Self::failed(&error, now);
                None
            }
        }
    }
}

impl Files {
    fn request(assets: &AssetServer, instance: u64) -> Self {
        let model = Tgi {
            type_id: oh_formats::types::MODL,
            group: 1,
            instance,
        };
        Self(assets.load(model), Vec::new())
    }

    /// Returns nothing until every image has arrived.
    fn poll(&mut self, assets: &AssetServer) -> Result<Option<Loaded>> {
        let Self(handle, images) = self;
        let object = match handle.state() {
            AssetState::Loading => return Ok(None),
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
                AssetState::Loading => return Ok(None),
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
        Ok(Some(Loaded {
            object,
            images: uploads,
            parts,
            ramps,
        }))
    }
}

impl Loaded {
    fn upload(
        self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
    ) -> Result<GpuMesh> {
        let lod = &self.object.lods[0];
        let images: Vec<_> = self
            .images
            .iter()
            .map(|image| {
                let (data, levels) = image.frame(0);
                match levels {
                    Some(levels) => preview.upload_image_levels(device, queue, data, levels),
                    None => preview.upload_image(device, queue, data),
                }
            })
            .collect();
        let images = preview.bind_images(&images);
        let mut mesh = preview.upload(device, &lod.mesh, &images, &self.parts)?;
        preview.set_mesh_particle_jets(device, &mut mesh, &lod.particle_jets, &self.ramps)?;
        Ok(mesh)
    }
}

#[cfg(test)]
pub(super) mod tests;
