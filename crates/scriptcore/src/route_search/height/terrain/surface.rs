//! Material maps of the mounted world, separate from collision geometry.

use crate::route_plan::Unsupported;
use anyhow::{ensure, Result};
use oh_formats::lot::{self, world_ground};

#[cfg(native_stubs)]
pub(crate) fn brush_surface(texture: oh_dbpf::Tgi) -> Result<u32> {
    use oh_formats::catalog_wall;
    use std::{collections::HashMap, sync::OnceLock};

    // The catalog has the lifetime of the installed resource index. Its
    // painted texture, rather than the brush tip, supplies the lookup key.
    static BRUSHES: OnceLock<HashMap<oh_dbpf::Tgi, u32>> = OnceLock::new();
    if let Some(map) = BRUSHES.get() {
        return Ok(map.get(&texture).copied().unwrap_or(0));
    }
    let vfs = crate::resources::player_vfs()?;
    let mut map = HashMap::new();
    for entry in vfs.iter_type(catalog_wall::TERRAIN_BRUSH_TYPE) {
        let (texture, index) = catalog_wall::parse_terrain_brush(&vfs.read(&entry)?)?;
        if index != 0 {
            map.insert(texture, index);
        }
    }
    let map = BRUSHES.get_or_init(|| map);
    Ok(map.get(&texture).copied().unwrap_or(0))
}

pub(super) enum Map {
    Stored(Vec<u8>),
    Layers {
        blend: world_ground::BlendMap<'static>,
        chunks: Vec<Vec<u8>>,
        materials: Vec<u8>,
    },
}

impl Map {
    pub(super) fn fallback(
        world_name: Option<&str>,
        table: &[u8],
        blend: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Self> {
        // Older worlds can have a replacement cache in an installed update.
        #[cfg(native_stubs)]
        if let Some(name) = world_name {
            let vfs = crate::resources::player_vfs()?;
            let key = oh_dbpf::Tgi {
                type_id: 0x08bf_4d18,
                group: 0,
                instance: crate::clip_ids::name_hash(name.as_bytes()),
            };
            if let Some(entry) = vfs.get(&key) {
                return Ok(Self::Stored(vfs.read(&entry)?.into_owned()));
            }
        }
        #[cfg(not(native_stubs))]
        let _ = world_name;
        let (table, records) = world_ground::parse_chunk_table(table)?;
        let blend = world_ground::owned_blend_map(blend()?)?;
        ensure!(
            table.size == blend.size && table.textures.len() == blend.layer_count(),
            "world material layers disagree"
        );
        let [width, depth] = table.size;
        ensure!(
            width % 256 == 0 && depth % 256 == 0,
            "invalid world paint dimensions"
        );
        let columns = width / 256;
        let mut chunks = vec![Vec::new(); (columns * (depth / 256)) as usize];
        ensure!(
            records.len() == chunks.len(),
            "incomplete world paint chunks"
        );
        for record in records {
            let [x, z] = record.origin;
            ensure!(
                record.size == [256, 256] && x % 256 == 0 && z % 256 == 0,
                "misaligned world paint chunk"
            );
            let chunk = &mut chunks[(z / 256 * columns + x / 256) as usize];
            ensure!(chunk.is_empty(), "duplicate world paint chunk");
            chunk.extend(record.layers);
        }
        let surfaces = match table.materials {
            Some(indices) => indices,
            #[cfg(native_stubs)]
            None => table
                .textures
                .into_iter()
                .map(brush_surface)
                .collect::<Result<Vec<_>>>()?,
            #[cfg(not(native_stubs))]
            None => anyhow::bail!("world needs the installed brush catalog"),
        };
        Ok(Self::Layers {
            blend,
            chunks,
            materials: surfaces.into_iter().map(|v| v as u8).collect(),
        })
    }

    pub(super) fn sample(&self, point: [u32; 2]) -> Result<u32, Unsupported> {
        let [x, z] = point;
        match self {
            Self::Stored(bytes) => {
                let map = lot::parse_world_surface_mask(bytes).map_err(|_| Unsupported)?;
                if x >= map.size[0] || z >= map.size[1] {
                    return Ok(0);
                }
                map.sample(x, z).map(u32::from).ok_or(Unsupported)
            }
            Self::Layers {
                blend,
                chunks,
                materials,
            } => {
                if x >= blend.size[0] || z >= blend.size[1] {
                    return Ok(0);
                }
                let chunk = z / 256 * (blend.size[0] / 256) + x / 256;
                let layers = &chunks[chunk as usize];
                let mut best = 0.;
                let mut selected = layers[0];
                // Rebuild just this cache cell. Higher layers win ties.
                for &layer in layers[1..].iter().rev() {
                    let value = blend.sample(usize::from(layer), point).ok_or(Unsupported)?;
                    let alpha = f32::from(value) * (1. / 255.);
                    if alpha < 0.01 {
                        continue;
                    }
                    if alpha > best {
                        best = alpha;
                        selected = layer;
                    }
                    if alpha >= 1. || best > 1. - alpha {
                        break;
                    }
                }
                Ok(u32::from(materials[usize::from(selected)]))
            }
        }
    }
}
