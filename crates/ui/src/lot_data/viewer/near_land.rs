//! The sharp land and streets around the camera when it is away from the lot.
//!
//! The land of the lot itself is part of the open lot. Everywhere else a tile of
//! 256 m shows its small distant picture until a thread has prepared its paint,
//! its dense mesh and its streets. Only a camera that comes to other tiles asks
//! for more, and a bounded number of tiles is kept.

use super::*;
use oh_assets::SharedVfs;

/// Tiles kept beside those of the lot. The camera needs four at most; the others
/// let it cross a border and come back for nothing.
const KEPT: usize = 6;
/// The most bytes that one tile may take on the GPU.
const TILE_BUDGET: usize = 160 << 20;
const TILE_METRES: u32 = 256;

/// The place of the lot in the world, whose frame all its meshes share.
#[derive(Clone)]
struct Place {
    world: PathBuf,
    origin: [f32; 3],
    heading: f32,
    axes: [[f32; 2]; 2],
    settings: TerrainLod,
}

/// Which tiles are held, and which one to ask for next.
struct Tiles<T> {
    /// The distant tiles of the world. Those of the lot are not among them.
    known: BTreeSet<[u32; 2]>,
    /// The tiles around the camera, nearest first.
    wanted: Vec<[u32; 2]>,
    /// Tiles that could not be prepared stay distant.
    failed: BTreeSet<[u32; 2]>,
    /// The tile that the camera left first comes first.
    held: Vec<([u32; 2], T)>,
}

impl<T> Tiles<T> {
    fn new(known: BTreeSet<[u32; 2]>) -> Self {
        Self {
            known,
            wanted: Vec::new(),
            failed: BTreeSet::new(),
            held: Vec::new(),
        }
    }

    fn look(&mut self, mut around: Vec<[u32; 2]>) {
        around.retain(|tile| self.known.contains(tile));
        if self.wanted != around {
            self.held.sort_by_key(|(tile, _)| around.contains(tile));
            self.wanted = around;
        }
    }

    fn next(&self) -> Option<[u32; 2]> {
        let held = |tile: &[u32; 2]| self.held.iter().any(|(held, _)| held == tile);
        (self.wanted.iter())
            .find(|tile| !held(tile) && !self.failed.contains(*tile))
            .copied()
    }

    /// Holds a new tile and returns the one that gives way to it.
    fn hold(&mut self, tile: [u32; 2], piece: T) -> Option<T> {
        self.held.push((tile, piece));
        (self.held.len() > KEPT).then(|| self.held.remove(0).1)
    }
}

/// One tile with sharp ground and streets, ready to be drawn.
pub struct LandPiece {
    ground: WorldContextMesh,
    streets: Option<ExteriorTerrainChunk>,
    bytes: usize,
    /// The camera is near enough for the sharp ground.
    near: bool,
}

impl LandPiece {
    /// The bytes that the tile takes on the GPU.
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

/// The work that prepares one tile, free of the open lot.
pub struct LandJob {
    place: Place,
    vfs: SharedVfs,
    tile: [u32; 2],
}

impl LandJob {
    /// Reads the tile and uploads it. The GPU work shares the device and the queue.
    pub fn run(
        self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        stop: &AtomicBool,
    ) -> Result<LandPiece> {
        let Self { place, vfs, tile } = self;
        let [x, origin_y, z] = place.origin;
        let ground = WorldGround {
            world: place.world.clone(),
            lot_origin: [x, z],
            lot_axes: place.axes,
            mask_origin: tile,
            mask_size: [TILE_METRES; 2],
            layers: Vec::new(),
        };
        let streets =
            installed::roads::load_tile(&place.world, &vfs, (place.origin, place.heading), tile)
                .context("streets")?;
        ensure_wanted(stop)?;
        let chunk = world_mesh::load(
            &place.world,
            &ground,
            origin_y,
            &[tile],
            WorldMeshLevels::Dense,
        )?
        .pop()
        .context("the tile has no mesh")?;
        let mesh = chunk.dense.context("the tile has no dense mesh")?;
        let street_bytes = streets.as_ref().map_or(0, |streets| streets.bytes());
        let budget = TILE_BUDGET
            .checked_sub(mesh.buffer_bytes() + street_bytes)
            .context("the tile exceeds its budget")?;
        let near = installed::world_ground::camera_paint(&vfs, &ground, budget)?;
        ensure_wanted(stop)?;
        let left = budget.saturating_sub(world_paint_bytes(&near));
        let far = installed::world_ground::camera_composite(&ground, left)?;
        let left = left.saturating_sub(world_paint_bytes(&far));
        // Some worlds have no maps of the light. The ground of the lot does without them too.
        let lights =
            installed::world_ground::camera_light_maps(&ground, &far.chunks, left / 2).ok();
        let normals =
            installed::world_ground::camera_normal_maps(&ground, &far.chunks, left / 2).ok();
        ensure_wanted(stop)?;

        let materials = preview.bind_images(std::iter::empty());
        let mut land = preview.upload(gpu.0, &mesh, &materials, &vec![None; mesh.parts.len()])?;
        let near_chunks = world_paint_chunks(&near);
        let far_chunks = world_paint_chunks(&far);
        preview.set_world_terrain_paint_with_maps(
            gpu,
            &mut land,
            &[],
            [1; 2],
            (
                &world_paint_source(&near, &near_chunks),
                Some(&world_paint_source(&far, &far_chunks)),
                lights
                    .as_ref()
                    .map(|maps| WorldTerrainLightMaps {
                        radius: maps.radius,
                        colors: &maps.colors,
                        origins: &maps.origins,
                    })
                    .as_ref(),
                normals
                    .as_ref()
                    .map(|maps| WorldTerrainNormalMaps {
                        normals: &maps.colors,
                        origins: &maps.origins,
                    })
                    .as_ref(),
            ),
            budget,
        )?;
        let paint_bytes = land.terrain_paint_bytes();
        ensure!(
            land.show_only_world_terrain(),
            "the tile has no world paint"
        );
        land.set_world_terrain_near_detail(gpu.1, 1, place.settings.near_baked_texel_metres());
        let streets = streets
            .map(|streets| {
                upload_streets(gpu, preview, streets, |mesh, _| {
                    mesh.light_street_by(&land);
                    Ok(())
                })
            })
            .transpose()?
            .and_then(|mut chunks| chunks.pop());
        Ok(LandPiece {
            bytes: mesh.buffer_bytes() + street_bytes + paint_bytes,
            ground: WorldContextMesh::new(land, &mesh).with_rim(&mesh, chunk.rim),
            streets,
            near: false,
        })
    }
}

/// The sharp tiles of an open lot.
pub(super) struct NearLand {
    place: Place,
    tiles: Tiles<LandPiece>,
}

impl NearLand {
    pub(super) fn new(
        ground: &WorldGround,
        (origin, heading): ([f32; 3], f32),
        settings: TerrainLod,
        distant: &[WorldContextMesh],
    ) -> Self {
        Self {
            place: Place {
                world: ground.world.clone(),
                origin,
                heading,
                axes: ground.lot_axes,
                settings,
            },
            tiles: Tiles::new(distant.iter().filter_map(|mesh| mesh.tile).collect()),
        }
    }

    /// Takes note of what the camera looks at.
    pub(super) fn look(&mut self, camera: &CameraView) {
        let Place {
            origin: [ox, oy, oz],
            axes: [ax, az],
            settings,
            ..
        } = self.place;
        let [x, _, z] = camera.target();
        let target = [ox + x * ax[0] + z * az[0], oz + x * ax[1] + z * az[1]];
        let eye_y = oy + camera.eye()[1];
        self.tiles.look(settings.chunks_around(target, eye_y));
        for (tile, piece) in &mut self.tiles.held {
            piece.near = settings.near_chunks(target, eye_y, &[*tile]) != 0;
        }
    }

    fn piece(&self, tile: [u32; 2]) -> Option<&LandPiece> {
        let held = self.tiles.held.iter().find(|(held, _)| *held == tile);
        held.map(|(_, piece)| piece)
    }
}

/// The land beyond the lot: each tile either sharp or distant.
pub(super) fn distant_batches<'a>(
    (distant, land): (&'a [WorldContextMesh], Option<&'a NearLand>),
    visible: impl Fn([[f32; 3]; 2]) -> bool + 'a,
) -> impl Iterator<Item = StaticBatch<'a>> + 'a {
    distant.iter().filter_map(move |mesh| {
        let sharp = land
            .zip(mesh.tile)
            .and_then(|(land, tile)| land.piece(tile))
            .filter(|piece| piece.near);
        sharp
            .map_or(mesh, |piece| &piece.ground)
            .batch_if_visible(&visible)
    })
}

/// The streets of the lot and of the sharp tiles, which know all of theirs.
pub(super) fn street_batches<'a>(
    (streets, land): (&'a [ExteriorTerrainChunk], Option<&'a NearLand>),
    near_mask: u8,
    visible: impl Fn([[f32; 3]; 2]) -> bool + Copy + 'a,
) -> impl Iterator<Item = StaticBatch<'a>> + 'a {
    let sharp = land.into_iter().flat_map(|land| &land.tiles.held);
    let sharp =
        sharp.filter_map(move |(_, piece)| piece.streets.as_ref()?.batch(piece.near, visible));
    let around = streets
        .iter()
        .enumerate()
        .filter_map(move |(index, chunk)| {
            if land.is_some_and(|land| land.piece(chunk.tile).is_some()) {
                return None;
            }
            chunk.batch(names(near_mask, index), visible)
        });
    around.chain(sharp)
}

/// Joins the sharp land and streets on screen to the distant land beside them.
pub(super) fn level_land(
    device: &wgpu::Device,
    (land, streets): (&mut [ExteriorTerrainChunk], &mut [ExteriorTerrainChunk]),
    near_mask: u8,
    distant: &[WorldContextMesh],
    near_land: Option<&mut NearLand>,
) -> Result<()> {
    let held = match near_land {
        Some(near) => near.tiles.held.as_mut_slice(),
        None => &mut [],
    };
    let near = |index| names(near_mask, index);
    let sharp: Vec<_> = (land.iter().enumerate())
        .filter(|(index, chunk)| chunk.is_sharp(near(*index)))
        .map(|(_, chunk)| chunk.tile)
        .chain((held.iter()).filter_map(|(tile, piece)| piece.near.then_some(*tile)))
        .collect();
    let tiles: Vec<_> = (land.iter().map(|chunk| chunk.tile))
        .chain(distant.iter().filter_map(|mesh| mesh.tile))
        .collect();
    let around =
        |tile| distant_neighbours(tile, |tile| tiles.contains(&tile) && !sharp.contains(&tile));
    let chunks = land.iter_mut().chain(streets);
    for chunk in chunks.filter(|chunk| sharp.contains(&chunk.tile)) {
        if let Some(mesh) = &mut chunk.dense {
            mesh.level(device, around(chunk.tile))?;
        }
    }
    for (tile, piece) in held.iter_mut().filter(|(_, piece)| piece.near) {
        let around = around(*tile);
        piece.ground.level(device, around)?;
        if let Some(mesh) = piece
            .streets
            .as_mut()
            .and_then(|chunk| chunk.dense.as_mut())
        {
            mesh.level(device, around)?;
        }
    }
    Ok(())
}

impl OpenLot {
    /// The tile of land that the last frame lacked. A camera that stands still
    /// asks for nothing once its tiles are there.
    pub fn wanted_land(&self) -> Option<[u32; 2]> {
        self.near_land.as_ref()?.tiles.next()
    }

    /// The work that prepares a tile on any thread.
    pub fn prepare_land(&self, tile: [u32; 2]) -> Option<LandJob> {
        Some(LandJob {
            place: self.near_land.as_ref()?.place.clone(),
            vfs: self.assets.shared_vfs(),
            tile,
        })
    }

    /// Shows a prepared tile. The one that gives way to it is returned, to be
    /// dropped away from the frames.
    pub fn show_land(&mut self, tile: [u32; 2], piece: LandPiece) -> Option<LandPiece> {
        match &mut self.near_land {
            Some(land) => land.tiles.hold(tile, piece),
            None => Some(piece),
        }
    }

    /// Leaves a tile distant that could not be prepared.
    pub fn give_up_land(&mut self, tile: [u32; 2]) {
        if let Some(land) = &mut self.near_land {
            land.tiles.failed.insert(tile);
        }
    }

    /// Takes all prepared tiles from a lot that is not on screen.
    pub fn release_land(&mut self) -> Vec<LandPiece> {
        let Some(land) = &mut self.near_land else {
            return Vec::new();
        };
        land.tiles.wanted.clear();
        let held = std::mem::take(&mut land.tiles.held);
        held.into_iter().map(|(_, piece)| piece).collect()
    }
}

#[cfg(test)]
pub(super) mod tests;
