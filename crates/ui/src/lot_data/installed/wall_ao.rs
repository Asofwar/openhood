use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, lot::room_grid::RoomGrid, types};
use oh_vfs::Vfs;
use oh_world::lot_detail::Status;

mod atlas;
mod exterior;
mod partition;
mod paint;
mod profile;
mod ray;

use partition::Partition;

/// Unit partition sides from the original saved graph. The room graph used
/// for cutaways has different edge IDs and omits some fences and attic walls.
pub(in crate::lot_data) struct WallSources {
    size: [u32; 2],
    platform_levels: std::collections::BTreeSet<i32>,
    sides: BTreeMap<i32, Vec<Side>>,
}

struct Side {
    cell: [i32; 2],
    sectors: [usize; 2],
    flags: Option<Partition>,
}

impl WallSources {
    pub(in crate::lot_data) fn read(package: &Package, key: Tgi, vfs: &Vfs) -> Result<Self> {
        let read = |type_id, group| {
            super::resource(
                package,
                Tgi {
                    type_id,
                    group,
                    ..key
                },
            )
        };
        // Lot graph slot +0x64 and its saved partition attribute table +0x6c.
        let graph = lot::parse_walls(&read(types::LOT_WALL, 0x002e_7b1e)?)?;
        let mut attributes =
            lot::parse_wall_edge_attributes(&read(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf)?)?;
        let bytes = read(types::LOT_KEYS, 0)?;
        let keys = lot::parse_key_table(&bytes)?;
        ensure!(
            graph.edges.len() == attributes.len(),
            "incomplete partition attributes"
        );
        let mut styles = BTreeMap::new();
        let mut sides = BTreeMap::<i32, Vec<Side>>::new();
        let size = graph.grid_size;
        let platform = lot::parse_walls(&read(types::LOT_WALL, 0x002e_7b01)?)?;
        ensure!(platform.grid_size == size, "platform graph dimensions");
        let platform_levels = platform.vertices.values().map(|v| v.floor).collect();
        let platform_key = Tgi { type_id: 0x9151_e6bc, group: 0, instance: 0x2a6f_465f_137c_e4c0 };
        let platform_style = partition::read(vfs, platform_key);
        for (is_platform, graph) in [(false, graph), (true, platform)] {
            for edge in graph.edges {
                let flags = if is_platform {
                    platform_style
                } else {
                    let ordinal = attributes.remove(&edge.id).context("missing partition attribute")?.metadata;
                    *styles.entry(ordinal).or_insert_with(|| partition::read(vfs,*keys.keys.get(&ordinal)?))
                };
                let [a,b] = edge.vertices.map(|id| &graph.vertices[&id]);
                ensure!(a.floor == b.floor, "partition endpoints span two floors");
                let points = [a.position,b.position];
                ensure!(points.iter().flatten().all(|&v| v.fract()==0. && (0.0..=127.).contains(&v)), "invalid partition coordinates");
                let [a_point,b_point] = points.map(|p| p.map(|v| v as i32));
                let floor = sides.entry(a.floor).or_default();
                floor.push(side(a_point, b_point, flags).context("unsupported partition direction")?);
                floor.push(side(b_point, a_point, flags).context("unsupported partition direction")?);
            }
        }
        // Each registered platform side follows the primary graph in the native queue.
        for floor in sides.values_mut() {
            let mut unique = BTreeMap::<_, Side>::new();
            for side in floor.drain(..) {
                unique.entry((side.cell, side.sectors))
                    .and_modify(|prior| {
                        prior.flags = partition::overlay(prior.flags, side.flags);
                    })
                    .or_insert(side);
            }
            floor.extend(unique.into_values());
        }
        Ok(Self {
            size: size.map(|v| v - 1),
            platform_levels,
            sides,
        })
    }

    pub(in crate::lot_data) fn first_pass(
        &self,
        grid: &RoomGrid<'_>,
        layer: u32,
        lowest_level: i32,
    ) -> Status {
        // A nonempty run needs its allocated rectangle and the height, surface
        // and sky occluders for each texel.
        match self.room_steps(grid, layer, lowest_level, 0) {
            Some(0) => Status::Complete,
            _ => Status::Unknown,
        }
    }

    /// Sum of the lengths (LightingWall +0x24) of this room's directed runs.
    /// Joining equal neighboring masks into a wall preserves their step sum.
    pub(in crate::lot_data) fn room_steps(
        &self,
        grid: &RoomGrid<'_>,
        layer: u32,
        lowest_level: i32,
        room: u16,
    ) -> Option<u32> {
        if self.size != grid.size || layer >= grid.levels {
            return None;
        }
        let level = i32::try_from(layer).ok()?.checked_add(lowest_level)?;
        let mut steps = 0u32;
        for side in self.sides.get(&level).into_iter().flatten() {
            let [Ok(x), Ok(z)] = side.cell.map(u32::try_from) else {
                continue;
            };
            // The solver discards direction writes outside its cell grid.
            if x >= self.size[0] || z >= self.size[1] {
                continue;
            }
            let ids = grid.cell(layer, x, z)?;
            if side.sectors.iter().all(|&s| ids[s] == room) {
                let partition = side.flags?;
                if partition.mask == 0 {
                    continue;
                }
                steps = steps.checked_add(1)?;
            }
        }
        Some(steps)
    }
}

fn side([x, z]: [i32; 2], [u, v]: [i32; 2], flags: Option<Partition>) -> Option<Side> {
    // C46EF0 chooses the owner cell; 6A9890 selects the room sectors
    // adjoining this side. Diagonal runs require both sectors to match.
    let (cell, sectors) = match (u - x, v - z) {
        (1, 0) => ([x, z], [0, 0]),
        (-1, 0) => ([u, z - 1], [2, 2]),
        (0, 1) => ([x - 1, z], [1, 1]),
        (0, -1) => ([x, v], [3, 3]),
        (1, 1) => ([x, z], [2, 3]),
        (-1, -1) => ([u, v], [0, 1]),
        (-1, 1) => ([u, z], [0, 3]),
        (1, -1) => ([x, v], [2, 1]),
        _ => return None,
    };
    Some(Side {
        cell,
        sectors,
        flags,
    })
}

/// The first exterior wall AO pass inspects only walls registered to room zero.
///
/// TS3W 1.67.2 builds those walls in eight directional walks. All four sectors
/// of a cell are tested before any surface can be registered. In particular,
/// the outside room need not occupy a whole cell to require a texture pass.
pub(in crate::lot_data) fn first_pass(grid: &RoomGrid<'_>, layer: u32) -> Status {
    if layer >= grid.levels {
        return Status::Unknown;
    }
    let [width, depth] = grid.size;
    for x in 0..width {
        for z in 0..depth {
            let Some(sectors) = grid.cell(layer, x, z) else {
                return Status::Failed;
            };
            if sectors.contains(&0) {
                // The wall-style masks, their eight directional runs and their
                // allocated atlas rectangles decide whether there is work.
                // The room grid alone cannot certify the texel pool.
                return Status::Unknown;
            }
        }
    }
    Status::Complete
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context, Result};
    use oh_dbpf::Package;
    use oh_formats::lot::{room_grid, rooms};

    #[test]
    fn certifies_an_empty_exterior_and_preserves_partial_cell_boundaries() {
        let mut data = [1u32, 1, 1, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        data.extend(
            [1u16, 1, 2, 2, 1, 2, 0, 2]
                .into_iter()
                .flat_map(u16::to_le_bytes),
        );
        let grid = room_grid::parse(&data).unwrap();
        assert_eq!(first_pass(&grid, 0), Status::Complete);
        assert_eq!(first_pass(&grid, 1), Status::Unknown);
        assert_eq!(first_pass(&grid, 2), Status::Unknown);
    }

    #[test]
    fn diagonal_partition_needs_both_matching_sectors_and_lighting_flags() {
        let partition = |flags| WallSources {
            size: [1, 1],
            platform_levels: Default::default(),
            sides: BTreeMap::from([(0, vec![side([0, 0], [1, 1], flags).unwrap()])]),
        };
        let data = |sectors: [u16; 4]| {
            let mut bytes = [1u32, 1, 1, 1]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>();
            bytes.extend(sectors.into_iter().flat_map(u16::to_le_bytes));
            bytes
        };
        let partial = data([0, 0, 1, 0]);
        let exterior = data([1, 1, 0, 0]);
        let partial = room_grid::parse(&partial).unwrap();
        let exterior = room_grid::parse(&exterior).unwrap();
        assert_eq!(partition(None).first_pass(&partial, 0, 0), Status::Complete);
        assert_eq!(partition(None).first_pass(&exterior, 0, 0), Status::Unknown);
        assert_eq!(
            partition(Some(Partition { mask: 8, attic: false })).first_pass(&exterior, 0, 0),
            Status::Unknown
        );
        assert_eq!(
            partition(Some(Partition::default())).first_pass(&exterior, 0, 0),
            Status::Complete
        );
    }

    #[test]
    #[ignore = "requires the Aurora Skies P01 saved world"]
    fn aurora_exterior_work_requires_rectangles_only_on_occupied_levels() -> Result<()> {
        let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("save NHD")?;
        let package = Package::open(std::path::PathBuf::from(path))?;
        let key = rooms::resource_key(0xae66_0050_4969_0af0);
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .context("room grid")?;
        let bytes = package.read(entry)?;
        let grid = room_grid::parse(&bytes)?;
        assert_eq!(grid.size, [64, 64]);
        assert_eq!(grid.levels, 5);
        for layer in 0..grid.levels {
            assert_eq!(first_pass(&grid, layer), Status::Unknown);
        }
        let game = std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("game directory")?,
        );
        let shared = game.join("GameData/Shared");
        let vfs = Vfs::new(vec![
            oh_vfs::Source::new(shared.join("Packages/FullBuild0.package"), 0),
            oh_vfs::Source::new(shared.join("Packages/DeltaBuild0.package"), 1),
            oh_vfs::Source::new(shared.join("DeltaPackages/p12/DeltaBuild_p12.package"), 2),
        ])?;
        let key = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: key.instance,
        };
        let description = super::super::resource(&package, key)?;
        let lowest = lot::parse_description(&description)?.level_range[0];
        let walls = WallSources::read(&package, key, &vfs)?;
        assert_eq!(walls.sides.values().map(Vec::len).sum::<usize>(), 2 * (1393 + 70 - 56));
        assert!(walls
            .sides
            .values()
            .flatten()
            .any(|side| side.flags == Some(Partition {mask:15, attic:false})));
        for layer in 0..4 {
            assert_eq!(walls.first_pass(&grid, layer, lowest), Status::Unknown);
        }
        assert_eq!(walls.first_pass(&grid, 4, lowest), Status::Complete);
        assert_eq!(lowest, -1);
        assert_eq!(walls.room_steps(&grid, 1, lowest, 1), Some(60));
        assert_eq!(walls.room_steps(&grid, 1, lowest, 2), Some(36));
        assert_eq!(walls.room_steps(&grid, 1, lowest, 6), Some(4));
        assert_eq!(walls.room_steps(&grid, 3, lowest, 32), Some(8));
        let height_bytes = super::super::resource(&package, Tgi { type_id: types::LOT_GRID, group: 0x0093_d6d4, ..key })?;
        let heights = lot::parse_height_grid(&height_bytes)?;
        let ao = walls.solve_ao(&package,key,&vfs,&grid,&heights,lowest)?;
        assert!(ao.maps().any(|(level, map)| level==1 && map.texels.iter().any(|&v| v<255)), "missing above-ground wall AO atlas");
        Ok(())
    }
}
