use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use anyhow::{bail, ensure, Result};
use glam::Vec3;
use oh_assets::AssetServer;
use oh_dbpf::Tgi;
use oh_render::{
    character_material::Compositor,
    preview::{
        wgpu, CameraView, GpuMesh, PixelLayout, PreparedTexture, PreviewRenderer, RenderTarget,
        SceneBatches, SceneLight, SceneRenderer, StaticBatch,
    },
    terrain::TerrainGrid,
};
use oh_vfs::Vfs;
use oh_world::neighborhood::CellCoord;
use oh_world::streets::{StreetNetwork, StreetRoute};

use crate::{
    lot_data::{
        demo,
        objects::{LotObjectGpu, LotObjects, ObjectStatus},
        prepare_terrain,
        structures::{prepare_structures, Structures},
    },
    viewer_data::TextureOptions,
};

use super::{CityStream, LoadedCell, LoadedLot};

mod streets;
use streets::StreetLayer;

const SURFACE_BUDGET: usize = 16 * 1024 * 1024;
const STREET_BUDGET: usize = 512 * 1024;
const ROUTE_BUDGET: usize = 128 * 1024;
const OBJECT_BUDGET: usize = 8 * 1024 * 1024;
const OBJECT_CAPACITY: u32 = 2048;

struct CellMeshes {
    revision: u32,
    meshes: Vec<GpuMesh>,
    bytes: usize,
}

/// GPU payload and outstanding work for the current renderable cells.
#[derive(Default)]
pub struct CityGraphicsStatus {
    pub rendered_cells: usize,
    pub pending_objects: usize,
    pub gpu_bytes: u64,
    pub gpu_budget: usize,
    pub last_visible_wait: Option<Duration>,
}

/// Uploads a bounded working set of cell surfaces and batches its authored objects.
pub struct CityGraphics {
    assets: AssetServer,
    objects: LotObjects,
    object_gpu: LotObjectGpu,
    compositor: Compositor,
    cells: BTreeMap<CellCoord, CellMeshes>,
    failed: BTreeMap<CellCoord, (u32, String)>,
    last_visible_wait: Option<Duration>,
    streets: Option<StreetLayer>,
    route: Option<StreetLayer>,
}

impl CityGraphics {
    /// Creates the shared object cache, instance buffer and terrain painter for a city.
    pub fn new(device: &wgpu::Device) -> Result<Self> {
        let options = TextureOptions {
            bc: device
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
            max_dimension: device.limits().max_texture_dimension_2d,
        };
        let assets = demo::open_assets(Vfs::new(Vec::new())?, 2, OBJECT_BUDGET, 0, options)?;
        let mut objects = LotObjects::new(&demo::courtyard(), 32.)?;
        objects.set_neighborhood_lots(std::iter::empty());
        Ok(Self {
            assets,
            objects,
            object_gpu: LotObjectGpu::new(device, OBJECT_CAPACITY, OBJECT_BUDGET as u64)?,
            compositor: Compositor::new(device, SURFACE_BUDGET),
            cells: BTreeMap::new(),
            failed: BTreeMap::new(),
            last_visible_wait: None,
            streets: None,
            route: None,
        })
    }

    /// Prepares authored road and sidewalk geometry independently of lot residency.
    pub fn show_streets(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        network: &StreetNetwork,
    ) -> Result<()> {
        self.streets = streets::surfaces(gpu, preview, network, STREET_BUDGET)?;
        Ok(())
    }

    /// Replaces the highlighted outdoor route, using a separate bounded mesh.
    pub fn show_route(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        network: &StreetNetwork,
        route: Option<&StreetRoute>,
    ) -> Result<()> {
        self.route = match route {
            Some(route) => streets::highlight(gpu, preview, network, route, ROUTE_BUDGET)?,
            None => None,
        };
        Ok(())
    }

    /// Renders admitted cells in one color/depth pass with a shared camera and shadows.
    pub fn draw(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        renderer: &SceneRenderer,
        target: &RenderTarget,
        camera: &CameraView,
        stream: &CityStream,
    ) -> Result<CityGraphicsStatus> {
        self.update(gpu, preview, camera, stream);
        let surfaces: Vec<_> = self
            .cells
            .values()
            .flat_map(|cell| &cell.meshes)
            .chain(
                self.streets
                    .iter()
                    .chain(&self.route)
                    .map(|layer| &layer.mesh),
            )
            .map(|mesh| StaticBatch { mesh, parts: None })
            .collect();
        let frame = self.objects.update(&self.assets, camera);
        let prepared = self.object_gpu.prepare(gpu, preview, &frame)?;
        renderer.draw(
            gpu,
            preview,
            target,
            camera,
            &SceneBatches {
                surfaces: &surfaces,
                objects: Some(prepared.scene_instances()),
            },
            SceneLight::default(),
        )?;
        Ok(CityGraphicsStatus {
            rendered_cells: self.cells.len(),
            pending_objects: self.assets.metrics().pending.max(
                frame
                    .objects
                    .values()
                    .filter(|state| matches!(state, ObjectStatus::Loading))
                    .count(),
            ),
            gpu_bytes: self
                .cells
                .values()
                .map(|cell| cell.bytes as u64)
                .sum::<u64>()
                + self
                    .streets
                    .iter()
                    .chain(&self.route)
                    .map(|layer| layer.bytes as u64)
                    .sum::<u64>()
                + prepared.stats.resident_bytes,
            gpu_budget: SURFACE_BUDGET + OBJECT_BUDGET,
            last_visible_wait: self.last_visible_wait,
        })
    }

    /// Frame preparation failures for the current working set.
    pub fn failures(&self) -> impl Iterator<Item = (CellCoord, &str)> {
        self.failed
            .iter()
            .map(|(&coord, (_, reason))| (coord, reason.as_str()))
    }

    fn update(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        camera: &CameraView,
        stream: &CityStream,
    ) {
        let requested: BTreeSet<_> = stream.requested().collect();
        let still_current = |coord: &CellCoord, revision| {
            requested.contains(coord) && stream.revision(*coord) == revision
        };
        let before = self.cells.len();
        self.cells
            .retain(|coord, cell| still_current(coord, cell.revision));
        self.failed
            .retain(|coord, (revision, _)| still_current(coord, *revision));
        let mut changed = self.cells.len() != before;

        let [x, _, z] = camera.eye();
        let neighborhood = stream.neighborhood();
        let half = f64::from(neighborhood.cell_size()) / 2.;
        let distance = |coord| {
            let [left, top] = neighborhood.cell_origin(coord);
            (left + half - f64::from(x)).hypot(top + half - f64::from(z))
        };
        let next = requested
            .into_iter()
            .filter(|coord| !self.cells.contains_key(coord) && !self.failed.contains_key(coord))
            .filter_map(|coord| stream.ready(coord).map(|cell| (coord, cell)))
            .min_by(|(a, _), (b, _)| distance(*a).total_cmp(&distance(*b)).then_with(|| a.cmp(b)));
        if let Some((coord, data)) = next {
            let revision = stream.revision(coord);
            let remaining = SURFACE_BUDGET
                - STREET_BUDGET
                - ROUTE_BUDGET
                - self.cells.values().map(|cell| cell.bytes).sum::<usize>();
            match cell_meshes(
                gpu,
                preview,
                &self.compositor,
                &data,
                neighborhood.cell_origin(coord),
                neighborhood.cell_size(),
                remaining,
            ) {
                Ok((meshes, bytes)) => {
                    self.cells.insert(
                        coord,
                        CellMeshes {
                            revision,
                            meshes,
                            bytes,
                        },
                    );
                    changed = true;
                    if let Some(wait) = stream.visible_wait(coord) {
                        self.last_visible_wait = Some(wait);
                    }
                }
                Err(error) => {
                    self.failed.insert(coord, (revision, format!("{error:#}")));
                }
            }
        }
        if changed {
            let cells: Vec<_> = self
                .cells
                .keys()
                .filter_map(|&coord| {
                    stream
                        .ready(coord)
                        .map(|data| (neighborhood.cell_origin(coord), data))
                })
                .collect();
            self.objects
                .set_neighborhood_lots(cells.iter().flat_map(|&(origin, ref cell)| {
                    cell.lots
                        .iter()
                        .map(move |lot| (&lot.spec, lot_origin(lot, origin)))
                }));
        }
    }
}

fn lot_origin(lot: &LoadedLot, cell: [f64; 2]) -> Vec3 {
    Vec3::new(
        cell[0] as f32 + lot.placement.offset[0] as f32,
        0.,
        cell[1] as f32 + lot.placement.offset[1] as f32,
    )
}

fn cell_meshes(
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
    compositor: &Compositor,
    cell: &LoadedCell,
    origin: [f64; 2],
    cell_width: u32,
    budget: usize,
) -> Result<(Vec<GpuMesh>, usize)> {
    let (device, queue) = gpu;
    let mut ground = TerrainGrid::new([1, 1], cell_width as f32, &[-0.08; 4])?.mesh(1)?;
    ground.translate([origin[0] as f32, 0., origin[1] as f32]);
    let mut bytes = ground.buffer_bytes() + 4;
    ensure!(bytes <= budget, "city surface budget exhausted");
    let materials = preview.upload_images(
        device,
        queue,
        &[PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: PixelLayout::Rgba8,
            data: vec![75, 88, 75, 255],
        }],
    );
    let mut surfaces = vec![preview.upload(device, &ground, &materials, &[Some(0)])?];
    let limit = device.limits().max_texture_dimension_2d;
    for lot in &cell.lots {
        let offset = lot_origin(lot, origin);
        let load = |key: Tgi| bail!("use the authored surface color for {key}");
        let mut terrain = prepare_terrain(&lot.spec, 32, load)?;
        terrain.mesh.translate(offset.to_array());
        let dimensions = lot
            .spec
            .size
            .map(|side| side.saturating_mul(6).clamp(64, 512).min(limit));
        let mut structures = prepare_structures(&lot.spec)?;
        let structure_bytes = structures.as_ref().map_or(0, structure_bytes);
        bytes += terrain.mesh.buffer_bytes()
            + (dimensions[0] * dimensions[1] * 4) as usize
            + structure_bytes;
        ensure!(bytes <= budget, "city surface budget exhausted");
        let color = terrain.paint(device, queue, compositor, dimensions)?;
        let material = preview.bind_terrain_color(device, color);
        surfaces.push(preview.upload(
            device,
            &terrain.mesh,
            &material,
            &vec![Some(0); terrain.mesh.parts.len()],
        )?);
        if let Some(structures) = &mut structures {
            structures.translate_horizontal([offset.x, offset.z]);
            surfaces.push(structures.upload(device, queue, preview, load)?.0);
        }
    }
    Ok((surfaces, bytes))
}

fn structure_bytes(structures: &Structures) -> usize {
    let colors: BTreeSet<_> = structures
        .parts()
        .iter()
        .map(|part| part.material)
        .collect();
    structures.mesh().buffer_bytes() + colors.len() * 4
}
