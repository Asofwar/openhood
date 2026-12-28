//! Rebuilds the building of an open lot after an edit, on a thread beside the
//! frames. They keep the old building until the new one is complete, and the
//! world around the lot, its models and its Sims stay where they are.

use super::*;
use oh_assets::SharedVfs;
use oh_formats::character_materials::Recipe;
use oh_render::preview::TerrainPaintGpu;
use oh_world::{lot_build, lot_lighting_job::LotLightingJob};

#[cfg(test)]
mod tests;

/// Where the streams of an installed lot come from.
#[derive(Clone)]
pub(super) struct Origin {
    pub(super) world: PathBuf,
    pub(super) key: Tgi,
    pub(super) base_world: Option<PathBuf>,
}

/// The live openings and finishes, read together with the edited streams.
#[derive(Default)]
pub struct LiveSurfaces {
    pub openings: Option<lot_build::Snapshot>,
    pub revision: u64,
    pub finishes: Vec<SurfaceMaterial>,
    /// The composed designs of the finishes that [`OpenLot::lacks_finish`] names.
    pub images: BTreeMap<Tgi, PreparedTexture>,
}

/// The work of one rebuild, free of the open lot.
pub struct LotRebuild {
    origin: Origin,
    vfs: SharedVfs,
    textures: TextureOptions,
    images: build_update::SurfaceImages,
    finishes: BTreeMap<Tgi, Recipe>,
    recipes: objects::Recipes,
    ground: Ground,
    paint: Option<TerrainPaintGpu>,
    placed: Placed,
    lighting: Option<LotLightingJob>,
    lamps: Option<installed::room_lights::LiveLights>,
    pond: Option<pond::Pond>,
    pools: pools::Shown,
}

/// The texture of a terrain layer, the size of its mask and the mask.
type PaintLayer = (Option<Tgi>, Option<[u32; 2]>, Vec<u8>);

/// The size of the lot and the paint of its ground.
#[derive(PartialEq)]
struct Ground {
    size: [u32; 2],
    paint: Vec<PaintLayer>,
}

/// What a rebuild does not touch: a change of it needs the whole lot anew.
#[derive(Clone, Copy, PartialEq)]
struct Placed {
    origin: [f32; 3],
    heading: f32,
}

/// The outcome of a rebuild.
pub enum Rebuilt {
    Building(Box<RebuiltBuilding>),
    /// The edit reached beyond the building, for the named reason.
    Whole(&'static str),
}

/// A complete building for [`OpenLot::install`].
pub struct RebuiltBuilding {
    lot: LotSpec,
    /// Unless the paint of the ground is still the same.
    paint: Option<TerrainPaintGpu>,
    /// Unless the pond is still the same.
    water: Option<pond::NewWater>,
    /// Unless the pools are still the same.
    pools: Option<pools::NewPools>,
    floor_holes: Vec<bool>,
    structures: Option<(Structures, GpuMesh)>,
    wall_geometry: LotDetailStatus,
    lighting: Option<LotLightingJob>,
    lamps: Option<installed::room_lights::LiveLights>,
    lowest_level: i32,
    display_level: i32,
    interior_lightmaps: interior_lightmaps::UploadedLightmaps,
    objects: LotObjects,
    probe: LotObjects,
    recipes: BTreeMap<Tgi, Recipe>,
    build: build_update::Building,
    finishes: finishes_live::Building,
    issues: Vec<String>,
}

pub(super) fn sorted_levels(lot: &LotSpec) -> Vec<LevelSpec> {
    let mut levels = lot.levels.clone();
    levels.sort_by(|a, b| a.elevation.total_cmp(&b.elevation).then(a.id.cmp(&b.id)));
    levels
}

impl Ground {
    fn of(lot: &LotSpec) -> Self {
        let texture = |id| {
            let material = lot.materials.iter().find(|material| material.id == id)?;
            Some(material.texture?.0)
        };
        let layers = lot.terrain.layers.iter();
        Self {
            size: lot.size,
            paint: layers
                .map(|layer| {
                    let texture = texture(layer.material);
                    (texture, layer.coverage_size, layer.coverage.clone())
                })
                .collect(),
        }
    }
}

/// The live paint of the ground with the layers that the lot has now.
fn repaint(
    old: &TerrainPaintGpu,
    lot: &LotSpec,
    vfs: &Vfs,
    gpu: (&wgpu::Device, &wgpu::Queue),
    preview: &PreviewRenderer,
) -> Result<TerrainPaintGpu> {
    let (mask_size, mips) = read_live_paint(vfs, lot, &mut old.budget())?;
    let layers = live_layers(lot, &mips);
    preview.repaint_terrain(gpu, old, &layers, mask_size)
}

impl LotRebuild {
    /// Reads the edited streams and prepares everything the frames need of
    /// the building. The GPU work shares the device and the queue.
    pub fn run(
        self,
        edits: LotEdits,
        live: LiveSurfaces,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        stop: &AtomicBool,
    ) -> Result<Rebuilt> {
        let origin = &self.origin;
        let base_world = origin.base_world.as_deref();
        let read = installed::read_lot_edit(&origin.world, origin.key, base_world, edits)?;
        let (mut lot, mut issues, mut parts) = (read.spec, read.issues, read.catalog);
        let placed = Placed {
            origin: parts.origin,
            heading: parts.heading,
        };
        let ground = Ground::of(&lot);
        if ground.size != self.ground.size {
            return Ok(Rebuilt::Whole("the lot has another size"));
        }
        if placed != self.placed {
            return Ok(Rebuilt::Whole("the lot moved"));
        }
        ensure_wanted(stop)?;
        let vfs = &*self.vfs;
        let paint = if ground == self.ground {
            None
        } else {
            let Some(old) = &self.paint else {
                return Ok(Rebuilt::Whole("the paint is baked into the ground"));
            };
            match repaint(old, &lot, vfs, (device, queue), preview) {
                Ok(paint) => Some(paint),
                Err(error) => {
                    eprintln!("The new paint of the ground: {error:#}");
                    return Ok(Rebuilt::Whole("the ground cannot be painted over"));
                }
            }
        };
        ensure_wanted(stop)?;
        let mut water = None;
        if let Some(pond) = &self.pond {
            match pond.follow(parts.water.take(), (device, queue), preview, vfs) {
                Ok(new) => water = new,
                Err(error) => issues.push(format!("Lot water: {error:#}")),
            }
        }
        let pools = (self.pools)
            .follow(&parts.pools, (device, queue), preview, vfs)
            .unwrap_or_else(|error| {
                issues.push(format!("Pool water: {error:#}"));
                None
            });
        ensure_wanted(stop)?;
        let mut furnished = Furnished::new(parts, &mut lot, vfs, &mut issues);
        let recipes = std::mem::take(&mut furnished.appearance.recipes);
        let same = self.recipes.read().is_ok_and(|known| {
            (recipes.iter()).all(|(key, new)| known.get(key).is_none_or(|old| old == new))
        });
        if !same {
            return Ok(Rebuilt::Whole("a colour recipe changed under its key"));
        }
        let mut images = self.images;
        images.changing = build_update::changing_images(&furnished.roof_details);
        images.retain(|key| {
            match (
                self.finishes.get(&key),
                furnished.finishes.recipes.get(&key),
            ) {
                (Some(old), Some(new)) => old == new,
                _ => true,
            }
        });
        let floor_holes = furnished.floor_holes(&lot);
        let mut objects = furnished.viewed_placements(&lot, placed.heading)?;
        let mut probe = furnished.placements(&lot)?;
        let interior_lightmaps = interior_lightmaps::UploadedLightmaps::new(
            interior_lightmaps::LightmapRooms::new(&furnished.room_surfaces),
            furnished.outer_shading(vfs),
        );
        let mut lamps = furnished.lamps.take();
        let lighting = furnished.lighting.take().map(|mut job| {
            if let (Some(new), Some(old)) = (&mut lamps, self.lamps) {
                new.follow(old, &mut job, |key| {
                    installed::room_lights::installed_lights(vfs, key)
                });
            }
            if let Some(old) = self.lighting {
                job.follow(old);
            }
            job.light_every_room();
            job
        });
        let wall_geometry = furnished.wall_geometry;
        let (lowest_level, display_level) = (furnished.lowest_level, furnished.display_level);
        let mut saved = lot.clone();

        let (mut build, mut finishes) = furnished.buildings(self.textures, images);
        // A cleared lot is left to the frame that installs the building.
        if let Some(openings) = live.openings.filter(|live| !live.cleared) {
            build.overrides = openings.openings;
            build.revision = openings.revision;
        }
        let mut rows = live.finishes;
        let stairs = finishes.stairs(&rows);
        finishes_live::keep_surfaces(&mut rows);
        let finishes_live::Painted {
            structures,
            designs,
            cuts,
        } = finishes_live::paint(&mut build, &mut lot, vfs, lowest_level, &rows)?;
        saved.walls.clone_from(&lot.walls);
        ensure_wanted(stop)?;
        let structures = structures
            .map(|structures| -> Result<_> {
                let mut composed = live.images;
                let load = |key| {
                    let (roof, finishes) = (&build.roof_details, &build.finishes);
                    build_update::material(roof, finishes, vfs, key, build.textures)
                };
                let mut new = structures.prepare_new_textures(
                    &build.images,
                    texture_threads(),
                    stop,
                    |key| {
                        ensure!(!designs.contains(&key), "missing composed finish");
                        load(key)
                    },
                );
                ensure_wanted(stop)?;
                for key in &designs {
                    if let Some(image) = composed.remove(key) {
                        new.insert(*key, Ok(image));
                    }
                }
                let mut images = std::mem::take(&mut build.images);
                let (mesh, errors) = structures.upload_keeping(
                    device,
                    queue,
                    preview,
                    &mut images,
                    // Two materials can share a texture; the second prepares its own.
                    |key| new.remove(&key).unwrap_or_else(|| load(key)),
                )?;
                let shown = structures.textures();
                images.retain(|key| shown.contains(&key));
                build.images = images;
                issues.extend(
                    errors
                        .into_iter()
                        .map(|(id, err)| format!("Surface material {id}: {err}")),
                );
                Ok((structures, mesh))
            })
            .transpose()?;
        if wall_geometry == LotDetailStatus::Complete {
            let structures = structures.as_ref().map(|(structures, _)| structures);
            furnish::name_missing_walls(&lot, structures, &mut issues);
        }
        finishes.built = build.revision;
        finishes.revision = live.revision;
        finishes.active = rows;
        objects.design_stairs().clone_from(&stairs);
        *probe.design_stairs() = stairs;
        probe.set_gates(cuts.gates.clone());
        objects.set_gates(cuts.gates);
        issues.extend(cuts.issues);
        Ok(Rebuilt::Building(Box::new(RebuiltBuilding {
            lot: saved,
            paint,
            water,
            pools,
            floor_holes,
            structures,
            wall_geometry,
            lighting,
            lamps,
            lowest_level,
            display_level,
            interior_lightmaps,
            objects,
            probe,
            recipes,
            build,
            finishes,
            issues,
        })))
    }
}

impl OpenLot {
    /// Whether the composed design of a finish has yet to reach the GPU.
    pub fn lacks_finish(&self, key: Tgi) -> bool {
        (self.build.as_ref()).is_some_and(|build| !build.images.holds(key))
    }

    /// Gathers what a rebuild of this lot needs. An authored lot has none.
    pub fn rebuild(&mut self) -> Option<LotRebuild> {
        let origin = self.origin.clone()?;
        let build = self.build.as_ref()?;
        let lot = self.scene.snapshot()?;
        Some(LotRebuild {
            origin,
            vfs: self.assets.shared_vfs(),
            textures: build.textures,
            images: build.images.clone(),
            finishes: build.finishes.recipes.clone(),
            recipes: Arc::clone(&self.recipes),
            ground: Ground::of(&lot),
            paint: self.terrain.terrain_paint(),
            placed: Placed {
                origin: self.world_origin?,
                heading: self.probe_yaw,
            },
            lighting: self
                .lot_lighting
                .as_ref()
                .map(|job| LotLightingJob::clone(job)),
            lamps: self.lamps.clone(),
            pond: self.pond.clone(),
            pools: self.pools.shown.clone(),
        })
    }

    /// Shows a rebuilt building from the next frame on.
    pub fn install(&mut self, device: &wgpu::Device, new: RebuiltBuilding) -> Result<()> {
        let mut lot = new.lot;
        let heights = &mut lot.terrain.heights;
        if let Some(ground) = self.terrain_update.cover(new.floor_holes, heights)? {
            self.terrain.replace_ground_cells(device, &ground)?;
        }
        if let Some(paint) = new.paint {
            self.terrain.replace_terrain_paint(paint);
        }
        if let Some(water) = new.water {
            self.replace_water(water);
        }
        if let Some(pools) = new.pools {
            self.pools.replace(pools);
        }
        let saved = lot.objects.len();
        self.object_gpu.reserve_instances(device, saved)?;
        self.levels = sorted_levels(&lot);
        // A new storey below the others moves the numbers of all of them.
        let lift = self.lot_lighting_lowest_level - new.lowest_level;
        self.scene.replace_building(lot, lift)?;
        match self.recipes.write() {
            Ok(mut recipes) => recipes.extend(new.recipes),
            Err(_) => anyhow::bail!("the object recipes are lost"),
        }
        self.structures = new.structures;
        self.wall_geometry = new.wall_geometry;
        self.lot_lighting = new.lighting.map(room_light::RoomLight::new);
        self.lamps = new.lamps;
        self.lot_lighting_lowest_level = new.lowest_level;
        self.lot_lighting_display_level = new.display_level;
        self.interior_lightmaps = new.interior_lightmaps;
        self.objects.replace_saved(new.objects);
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.replace_saved(new.probe);
            probe.scene_changed();
        }
        self.build = Some(new.build);
        self.finishes_live = Some(new.finishes);
        self.weather.changed_structure();
        self.floor_marks = floor_marks::FloorMarks::default();
        self.unplaced_models.clear();
        self.visible_parts.clear();
        self.visible_levels.clear();
        self.structure_issues = new.issues;
        Ok(())
    }
}
