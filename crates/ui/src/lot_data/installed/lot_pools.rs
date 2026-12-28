//! Water of the pools of a lot, a flat square on each of their cells.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    catalog_foundation,
    lot::{self, floors, room_grid},
    rcol::Mesh,
    texture, types,
};
use oh_render::preview::{prepare_mesh, PixelLayout, PreparedCube, PreparedMesh, PreparedTexture};
use oh_vfs::Vfs;

use crate::viewer_data::load_sky_reflection_placeholder;

/// The water lies this far below the floor around the pool, in metres.
const BELOW_FLOOR: f32 = 0.25;
/// Lots before this version count the foundation layers from the ground and
/// keep the pools there on it, although the bottom lies in the storey below.
/// The first edit of the foundations gives such a lot a layer for each storey.
const LAYERS_WITH_BASEMENTS: u16 = 40;
/// `pool_layer1_n` and `pool_layer2_n`.
/// Group and instance of the drops, which only the pack with weather has.
const RAINDROPS: (u32, u64) = (0x7800_0000, 0x9c3d_83f9_d218_469f);
const RIPPLES: [u64; 2] = [0x4c5d_2ae8_690a_de75, 0x4c59_2ae8_6906_f52a];

/// Cells with a foundation of any kind. The catalog tells which are pools.
#[derive(Default)]
pub(in crate::lot_data) struct Pools {
    cells: Vec<Cell>,
    origin: [f32; 3],
    heading: f32,
}

struct Cell {
    /// The storey above the foundation, counted from the lowest one.
    level: u32,
    at: [u32; 2],
    products: [i32; 4],
    /// Height of the floor of that storey.
    floor: f32,
    indoors: bool,
}

/// Reads the foundations below each storey, with the rooms above them.
pub(super) fn read(
    package: &Package,
    lot: &lot::Description<'_>,
    heights: &lot::HeightGrid<'_>,
    instance: u64,
) -> Result<Pools> {
    let mut pools = Pools {
        cells: Vec::new(),
        origin: lot.origin,
        heading: lot.heading,
    };
    let key = floors::deck_foundation_key(instance);
    if !(package.entries().iter()).any(|entry| entry.tgi == key && entry.has_stream()) {
        return Ok(pools);
    }
    let bytes = super::resource(package, key)?;
    let layer = floors::DeckFoundationLayer::parse(&bytes)?;
    let [width, depth, layers] = layer.dimensions();
    ensure!(
        [width, depth] == lot.dimensions,
        "foundations disagree with the lot dimensions"
    );
    let [low, high] = lot.level_range;
    let ground = low.unsigned_abs();
    let from_ground = lot.version < LAYERS_WITH_BASEMENTS
        && i64::from(layers) != i64::from(high) - i64::from(low) + 1;
    for stored in 0..layers {
        let level = match (from_ground, stored) {
            (false, _) => stored + 1,
            (true, 0) => ground,
            (true, _) => ground + stored + 1,
        };
        for at in (0..width).flat_map(|x| (0..depth).map(move |z| [x, z])) {
            let products = (layer.products(at.map(|side| side as i32), stored))
                .context("missing foundation cell")?;
            if products == [-1; 4] {
                continue;
            }
            // Nothing stands on the foundations of the highest storey.
            let Some(floor) = heights.sample(level, at[0], at[1]) else {
                continue;
            };
            pools.cells.push(Cell {
                level,
                at,
                products,
                floor,
                indoors: false,
            });
        }
    }
    if !pools.cells.is_empty() {
        let read = |type_id, group| {
            let key = lot::companion_key(key, type_id);
            super::resource(package, Tgi { group, ..key })
        };
        let index = room_grid::parse_index(&read(types::ROOM_INDEX, room_grid::INDEX_GROUP)?)?;
        let rooms = read(types::LOT_GRID, room_grid::GROUP)?;
        let rooms = room_grid::parse(&rooms)?;
        for cell in &mut pools.cells {
            cell.indoors = rooms
                .cell(cell.level, cell.at[0], cell.at[1])
                .is_some_and(|ids| ids.iter().all(|id| !index.exterior.contains(id)));
        }
    }
    Ok(pools)
}

impl Pools {
    /// The water by storey: positions in the frame of the lot, UVs in world XZ
    /// and 1 in normal.x indoors.
    pub(in crate::lot_data) fn meshes(&self, vfs: &Vfs) -> Result<BTreeMap<u32, PreparedMesh>> {
        if self.cells.is_empty() {
            return Ok(BTreeMap::new());
        }
        let pools = super::fences::foundation_products(vfs, catalog_foundation::POOL);
        self.surfaces(&pools)
            .iter()
            .map(|(&level, mesh)| Ok((level, prepare_mesh(mesh)?)))
            .collect()
    }

    /// A pool with a round or slanted rim covers whole cells too: its water runs
    /// below the floor behind the rim.
    fn surfaces(&self, pools: &BTreeSet<i32>) -> BTreeMap<u32, Mesh> {
        let mut levels = BTreeMap::<u32, Mesh>::new();
        for cell in &self.cells {
            if !cell.products.iter().any(|product| pools.contains(product)) {
                continue;
            }
            let mesh = levels.entry(cell.level).or_default();
            let base = mesh.positions.len() as u32;
            let [x, z] = cell.at;
            for [x, z] in [[x, z], [x, z + 1], [x + 1, z + 1], [x + 1, z]] {
                let [x, z] = [x as f32, z as f32];
                mesh.positions.push([x, cell.floor - BELOW_FLOOR, z]);
                mesh.normals
                    .push([f32::from(u8::from(cell.indoors)), 0., 0.]);
                mesh.uvs.push(super::lot_water::world_xz(
                    self.origin,
                    self.heading,
                    [x, z],
                ));
            }
            mesh.indices
                .extend([0, 1, 2, 0, 2, 3].map(|corner| base + corner));
        }
        levels
    }
}

pub(in crate::lot_data) struct Material {
    pub ripples: [Vec<PreparedTexture>; 2],
    pub sky: PreparedCube,
}

/// The same in every world: no settings of a world change the water of pools.
pub(in crate::lot_data) fn load_material(vfs: &Vfs, max_dimension: u32) -> Result<Material> {
    let ripples = |instance| load_map(vfs, (0, instance), max_dimension);
    let (sky, _) = load_sky_reflection_placeholder(vfs, max_dimension, 16 << 20)?;
    Ok(Material {
        ripples: [ripples(RIPPLES[0])?, ripples(RIPPLES[1])?],
        sky,
    })
}

/// The map of the drops that fall on any water in the rain.
pub(in crate::lot_data) fn load_raindrops(
    vfs: &Vfs,
    max_dimension: u32,
) -> Result<Vec<PreparedTexture>> {
    load_map(vfs, RAINDROPS, max_dimension)
}

fn load_map(
    vfs: &Vfs,
    (group, instance): (u32, u64),
    max_dimension: u32,
) -> Result<Vec<PreparedTexture>> {
    let key = Tgi {
        type_id: types::DDS,
        group,
        instance,
    };
    let entry = vfs
        .get(&key)
        .with_context(|| format!("missing water map {key}"))?;
    let bytes = vfs.read(&entry)?;
    let image = texture::parse(&bytes)?;
    ensure!(image.face_count() == 1, "water map {key} is a cube");
    (image.mips().iter().enumerate())
        .map(|(level, mip)| {
            let (width, height) = mip.dimensions();
            ensure!(
                width.max(height) <= max_dimension,
                "water map {key} exceeds the GPU dimension limit"
            );
            Ok(PreparedTexture {
                size: [width, height],
                row_pitch: width * 4,
                layout: PixelLayout::Rgba8,
                data: image.to_rgba8_face(0, level)?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;

    const LOT: u64 = 0x77;
    const POOL: i32 = 5;

    fn grid(dimensions: [u32; 3], cells: impl IntoIterator<Item = u8>) -> Vec<u8> {
        let header = [1, dimensions[0], dimensions[1], dimensions[2]];
        let mut bytes: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).collect();
        bytes.extend(cells);
        bytes
    }

    /// A lot of two cells by one with a cellar, whose foundations are `decks`,
    /// layer by layer. The second cell of the ground floor is a room.
    fn pools(version: u16, decks: &[[[i32; 4]; 2]]) -> Result<Pools> {
        let mut writer = PackageWriter::new();
        let layers = decks.len() as u32;
        let cells = decks
            .iter()
            .flatten()
            .flatten()
            .flat_map(|p| p.to_le_bytes());
        let key = floors::deck_foundation_key(LOT);
        writer.add(key, &grid([2, 1, layers], cells), false)?;
        let labels = [[0_u16; 4], [0; 4], [0; 4], [7; 4], [0; 4], [0; 4]];
        let labels = labels.into_iter().flatten().flat_map(u16::to_le_bytes);
        let group = room_grid::GROUP;
        let room = lot::companion_key(key, types::LOT_GRID);
        writer.add(Tgi { group, ..room }, &grid([2, 1, 3], labels), false)?;
        let index = [9, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 7, 0];
        let group = room_grid::INDEX_GROUP;
        let room = lot::companion_key(key, types::ROOM_INDEX);
        writer.add(Tgi { group, ..room }, &index, false)?;
        let package = Package::from_bytes(writer.finish()?)?;
        let heights = grid(
            [3, 2, 3],
            [0_f32, 3., 6.]
                .into_iter()
                .flat_map(|floor| [floor; 6])
                .flat_map(f32::to_le_bytes),
        );
        let lot = lot::Description {
            version,
            origin: [100., 7., 200.],
            dimensions: [2, 1],
            level_range: [-1, 1],
            ..Default::default()
        };
        read(&package, &lot, &lot::parse_height_grid(&heights)?, LOT)
    }

    const NONE: [i32; 4] = [-1; 4];

    #[test]
    fn a_pool_has_water_under_the_floor_of_the_storey_above_its_bottom() -> Result<()> {
        let decks = [
            [[POOL; 4], [POOL, -1, -1, -1]],
            [[9; 4], [POOL; 4]],
            [NONE; 2],
        ];
        let levels = pools(60, &decks)?.surfaces(&BTreeSet::from([POOL]));
        assert_eq!(levels.keys().copied().collect::<Vec<_>>(), [1, 2]);
        let yard = &levels[&1];
        assert_eq!(
            yard.indices.len(),
            12,
            "a slanted rim covers its whole cell"
        );
        assert!(yard.positions.iter().all(|&[_, y, _]| y == 2.75));
        assert_eq!(yard.uvs[2], [101., 201.]);
        let indoors: Vec<_> = yard.normals.iter().map(|normal| normal[0]).collect();
        assert_eq!(indoors, [0., 0., 0., 0., 1., 1., 1., 1.]);
        // Another storey keeps its own mesh, without the platform beside it.
        assert_eq!(levels[&2].positions[0], [1., 5.75, 0.]);
        assert_eq!(levels[&2].indices.len(), 6);
        Ok(())
    }

    #[test]
    fn an_old_lot_keeps_its_pool_on_the_ground_layer() -> Result<()> {
        let decks = [[[POOL; 4], NONE], [NONE; 2]];
        let levels = pools(33, &decks)?.surfaces(&BTreeSet::from([POOL]));
        assert_eq!(levels.keys().copied().collect::<Vec<_>>(), [1]);
        assert_eq!(levels[&1].positions[0], [0., 2.75, 0.]);
        Ok(())
    }

    #[test]
    fn an_edited_old_lot_has_water_on_every_storey() -> Result<()> {
        // With its layer for the cellar, which the editor adds.
        let decks = [[[POOL; 4], NONE], [NONE, [POOL; 4]], [NONE; 2]];
        let levels = pools(33, &decks)?.surfaces(&BTreeSet::from([POOL]));
        assert_eq!(levels.keys().copied().collect::<Vec<_>>(), [1, 2]);
        assert_eq!(levels[&1].positions[0], [0., 2.75, 0.]);
        assert_eq!(levels[&2].positions[0], [1., 5.75, 0.]);
        Ok(())
    }

    #[test]
    fn only_pools_hold_water() -> Result<()> {
        let decks = [[[9; 4], NONE], [NONE; 2], [NONE; 2]];
        assert!(pools(60, &decks)?
            .surfaces(&BTreeSet::from([POOL]))
            .is_empty());
        Ok(())
    }

    /// No player has edited these lots, and every old one has its pools in the
    /// ground.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with the installed worlds"]
    fn the_pools_of_every_old_installed_lot_lie_in_the_ground() -> Result<()> {
        let (_, sources, worlds) = super::super::installed_worlds()?;
        let vfs = Vfs::new(sources)?;
        let mut basements = 0;
        for path in worlds {
            let package = Package::open(&path)?;
            for entry in package.entries() {
                if entry.tgi.type_id != types::LDES {
                    continue;
                }
                let bytes = package.read(entry)?;
                let lot = lot::parse_description(&bytes)?;
                if lot.version >= LAYERS_WITH_BASEMENTS {
                    continue;
                }
                let id = entry.tgi.instance;
                let heights = super::super::resource(&package, floors::height_grid_key(id))?;
                let pools = read(&package, &lot, &lot::parse_height_grid(&heights)?, id)?;
                let ground = lot.level_range[0].unsigned_abs();
                for level in pools.meshes(&vfs)?.into_keys() {
                    assert_eq!(level, ground, "lot {id:016X}");
                    basements += u32::from(ground > 1);
                }
            }
        }
        assert!(basements > 0);
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with the installed game"]
    fn the_installed_map_of_drops_dents_the_water_in_places() -> Result<()> {
        let (_, sources, _) = super::super::installed_worlds()?;
        let drops = load_raindrops(&Vfs::new(sources)?, 8192)?;
        let red: Vec<_> = drops[0].data.iter().step_by(4).collect();
        let dented = red.iter().filter(|red| ***red < 128).count();
        assert!(
            dented > 0 && dented < red.len() / 4,
            "{dented} of {}",
            red.len()
        );
        Ok(())
    }
}
