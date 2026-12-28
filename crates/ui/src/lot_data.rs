use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Mutex, PoisonError,
};

use anyhow::Result;
use oh_dbpf::Tgi;
use oh_render::{
    character_material::{ComposedTexture, Compositor},
    preview::{wgpu, PixelLayout, PreparedMesh, PreparedTexture},
    terrain::{self, Paint, PaintLayer, TerrainGrid},
};
use oh_world::lot::{LotSpec, MaterialSpec};

/// Bridge between fixed-tick simulation events and the audio mixer.
pub mod audio;
/// Shared interactive character session and reproducible scenario on Courtyard.
pub mod character_demo;
/// Procedurally authored demonstration lot and resources.
pub mod demo;
/// Repeatable household session on Courtyard with optional local tuning.
pub mod household_demo;
/// Import of locally installed world packages.
pub mod installed;
/// Room light solver adapter for the interior light-map renderer.
mod interior_lightmap_solver;
/// Light maps of room floors and wall sides on the minimum shader level.
mod interior_lightmaps;
/// Shared loading, visibility and instanced drawing for lot objects.
pub mod objects;
/// Shading maps of roofs and outer walls.
mod outer_shading;
/// Playback of authored lot sounds on the native audio endpoint.
pub mod output;
/// Structure geometry and camera-dependent cutaway for authored lots.
pub mod structures;
/// Scene loading and rendering shared by the viewer and its checks.
pub mod viewer;

/// CPU terrain mesh and the paint inputs resolved from an authored lot.
pub struct TerrainPreview<'a> {
    pub mesh: PreparedMesh,
    /// Material IDs that used their authored colors after a failed texture lookup.
    pub texture_errors: BTreeMap<u32, String>,
    base: u32,
    layers: Vec<(u32, [u32; 2], &'a [u8])>,
    images: BTreeMap<u32, PreparedTexture>,
}

impl TerrainPreview<'_> {
    /// Composes color shared by every chunk at the requested output resolution.
    pub fn paint(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &Compositor,
        output_size: [u32; 2],
    ) -> Result<ComposedTexture> {
        self.paint_on(
            device,
            queue,
            compositor,
            output_size,
            &self.images[&self.base],
        )
    }

    fn paint_on(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &Compositor,
        output_size: [u32; 2],
        base: &PreparedTexture,
    ) -> Result<ComposedTexture> {
        let layers = self.paint_layers();
        terrain::paint(
            device,
            queue,
            compositor,
            &Paint {
                output_size,
                base,
                layers: &layers,
            },
        )
    }

    fn paint_layers(&self) -> Vec<PaintLayer<'_>> {
        self.layers
            .iter()
            .map(|&(id, size, coverage)| PaintLayer {
                image: &self.images[&id],
                coverage,
                size,
            })
            .collect()
    }
}

/// Builds the terrain mesh and loads each referenced image once per material.
///
/// The loader can use the shared DDS preparation path and choose BC or RGBA for
/// the device. A missing or unreadable image uses its material's sRGBA color.
pub fn prepare_terrain(
    lot: &LotSpec,
    chunk_cells: u32,
    load_texture: impl FnMut(Tgi) -> Result<PreparedTexture>,
) -> Result<TerrainPreview<'_>> {
    prepare_terrain_with_holes(lot, chunk_cells, &[], load_texture)
}

/// Like [`prepare_terrain`], without the cells marked in `holes` (X fastest, or empty).
pub fn prepare_terrain_with_holes<'a>(
    lot: &'a LotSpec,
    chunk_cells: u32,
    holes: &[bool],
    load_texture: impl FnMut(Tgi) -> Result<PreparedTexture>,
) -> Result<TerrainPreview<'a>> {
    lot.validate()?;
    let mesh = TerrainGrid::new(lot.size, lot.cell_size, &lot.terrain.heights)?
        .mesh_with_holes(chunk_cells, holes)?;
    let base = lot.terrain.material;
    let layers: Vec<_> = lot
        .terrain
        .layers
        .iter()
        .map(|layer| {
            let size = layer.coverage_size.unwrap_or(lot.size.map(|side| side + 1));
            (layer.material, size, layer.coverage.as_slice())
        })
        .collect();
    let used: BTreeSet<_> = std::iter::once(base)
        .chain(layers.iter().map(|&(id, _, _)| id))
        .collect();
    let (images, texture_errors) = load_lot_images(&lot.materials, &used, load_texture);
    Ok(TerrainPreview {
        mesh,
        texture_errors,
        base,
        layers,
        images,
    })
}

type TextureErrors = BTreeMap<u32, String>;

/// Prepares each used material's texture once on `threads` scoped threads,
/// for [`load_lot_images`] to take. Empty after `stop`.
fn prepare_lot_textures(
    materials: &[MaterialSpec],
    used: &BTreeSet<u32>,
    threads: usize,
    stop: &AtomicBool,
    prepare: impl Fn(Tgi) -> Result<PreparedTexture> + Sync,
) -> BTreeMap<Tgi, Result<PreparedTexture>> {
    let keys: BTreeSet<_> = materials
        .iter()
        .filter(|material| used.contains(&material.id))
        .filter_map(|material| Some(material.texture?.0))
        .collect();
    let keys: Vec<_> = keys.into_iter().collect();
    let next = AtomicUsize::new(0);
    let done = Mutex::new(BTreeMap::new());
    let work = || {
        while !stop.load(Ordering::Relaxed) {
            let Some(&key) = keys.get(next.fetch_add(1, Ordering::Relaxed)) else {
                break;
            };
            let texture = oh_assets::background::share(false, || prepare(key));
            done.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(key, texture);
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads.min(keys.len()) {
            scope.spawn(work);
        }
        work();
    });
    done.into_inner().unwrap_or_else(PoisonError::into_inner)
}

fn load_lot_images(
    materials: &[MaterialSpec],
    used: &BTreeSet<u32>,
    mut load_texture: impl FnMut(Tgi) -> Result<PreparedTexture>,
) -> (BTreeMap<u32, PreparedTexture>, TextureErrors) {
    let mut images = BTreeMap::new();
    let mut texture_errors = BTreeMap::new();
    for material in materials
        .iter()
        .filter(|material| used.contains(&material.id))
    {
        let resolved = material.texture.and_then(|key| match load_texture(key.0) {
            Ok(texture) => Some(texture),
            Err(err) => {
                texture_errors.insert(material.id, format!("{:#}", err));
                None
            }
        });
        images.insert(
            material.id,
            resolved.unwrap_or_else(|| PreparedTexture {
                size: [1, 1],
                row_pitch: 4,
                layout: PixelLayout::Rgba8,
                data: material.color.to_vec(),
            }),
        );
    }
    (images, texture_errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_world::lot::AssetKey;

    fn material(id: u32, texture: Option<u64>) -> MaterialSpec {
        MaterialSpec {
            id,
            color: [1, 2, 3, 4],
            texture: texture.map(|instance| AssetKey(key(instance))),
        }
    }

    fn key(instance: u64) -> Tgi {
        Tgi {
            type_id: 1,
            group: 0,
            instance,
        }
    }

    #[test]
    fn each_used_texture_is_prepared_once_whatever_the_threads() {
        let mut materials: Vec<_> = (0..40).map(|id| material(id, Some(id.into()))).collect();
        materials.push(material(40, Some(7)));
        materials.push(material(41, None));
        let used = (3..42).collect();
        for threads in [0, 1, 4, 64] {
            let calls = AtomicUsize::new(0);
            let stop = AtomicBool::new(false);
            let textures = prepare_lot_textures(&materials, &used, threads, &stop, |key| {
                calls.fetch_add(1, Ordering::Relaxed);
                anyhow::ensure!(key.instance != 5, "broken texture");
                Ok(PreparedTexture {
                    size: [1, 1],
                    row_pitch: 4,
                    layout: PixelLayout::Rgba8,
                    data: vec![key.instance as u8; 4],
                })
            });
            assert_eq!(calls.into_inner(), 37, "{threads} threads");
            assert!(textures.keys().copied().eq((3..40).map(key)));
            for (key, texture) in textures {
                match texture {
                    Ok(texture) => assert_eq!(texture.data, [key.instance as u8; 4]),
                    Err(error) => {
                        assert_eq!((key.instance, &*error.to_string()), (5, "broken texture"))
                    }
                }
            }
        }
    }

    #[test]
    fn a_lot_no_longer_wanted_prepares_no_further_textures() {
        let materials: Vec<_> = (0..40).map(|id| material(id, Some(id.into()))).collect();
        let stop = AtomicBool::new(false);
        let textures = prepare_lot_textures(&materials, &(0..40).collect(), 1, &stop, |key| {
            stop.store(key.instance == 2, Ordering::Relaxed);
            anyhow::bail!("unused")
        });
        assert_eq!(textures.len(), 3);
    }
}
