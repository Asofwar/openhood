//! A building shell is transparent from or to one of its rooms. The room
//! manager classifies a room using its first occupied tile, not the tile
//! containing the endpoint of the ray.

use oh_formats::lot::rooms::RoomGrid;

use crate::{
    route_plan::Unsupported,
    route_search::{
        planner::world_grid::{bounds, overlap},
        world::SavedSearchWorld,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RoomTile {
    layer: u32,
    x: i32,
    z: i32,
    mask: u8,
}

fn first_tile(grid: &RoomGrid<'_>, room: i16) -> Option<RoomTile> {
    if room == 0 {
        return None;
    }
    let [width, depth, layers] = grid.dimensions();
    for layer in 0..layers {
        for z in 0..depth as i32 {
            for x in 0..width as i32 {
                let mut mask = 0;
                for sector in 0..4 {
                    if grid.room_in_sector([x, z], layer, sector) == Some(room) {
                        mask |= 1 << sector;
                    }
                }
                if mask != 0 {
                    return Some(RoomTile { layer, x, z, mask });
                }
            }
        }
    }
    None
}

impl RoomTile {
    fn covered(self, polygons: &[Vec<[f32; 2]>]) -> bool {
        let (x, z) = (self.x as f32, self.z as f32);
        let corners = [[x, z], [x + 1.0, z], [x + 1.0, z + 1.0], [x, z + 1.0]];
        let center = [x + 0.5, z + 0.5];
        for sector in 0..4 {
            if self.mask & (1 << sector) == 0 {
                continue;
            }
            let triangle = [corners[(sector + 1) % 4], corners[sector], center];
            let limits = bounds(&triangle).expect("three vertices");
            if polygons.iter().any(|polygon| {
                bounds(polygon).is_some_and(|bbox| overlap(&triangle, limits, polygon, bbox))
            }) {
                return true;
            }
        }
        false
    }
}

impl SavedSearchWorld<'_> {
    pub(super) fn shell_room(
        &self,
        lot: u64,
        shell: u64,
        endpoints: [[f32; 3]; 2],
    ) -> Result<bool, Unsupported> {
        self.trace_stage("goal.slots.shell");
        let view = self.view(lot)?;
        let grids = self.grids(lot)?;
        let grid = grids.room_grid(0)?;
        let mut previous = None;
        for position in endpoints {
            let local = view.local(position);
            if !(0.0..grids.width as f32).contains(&local.x)
                || !(0.0..grids.depth as f32).contains(&local.z)
            {
                continue;
            }
            let level = view.nearest_level(local, false)?;
            let Some(layer) = view.layer(level) else {
                continue;
            };
            let room = grid.room([local.x, local.z], layer).ok_or(Unsupported)?;
            if room == 0 || previous == Some(room) {
                continue;
            }
            previous = Some(room);
            let tile = first_tile(&grid, room).ok_or(Unsupported)?;
            let level = grids
                .lowest
                .checked_add(i32::try_from(tile.layer).map_err(|_| Unsupported)?)
                .ok_or(Unsupported)?;
            if tile.covered(&self.placement_outlines(shell, level, 0x14)?) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::lot::rooms;

    #[test]
    fn first_room_tile_orders_rows_before_columns_and_keeps_the_sector_mask() {
        let mut cells = [0_i16; 32];
        // Raw grid storage is in column order. The room ranges are in row order.
        cells[4] = 7;
        cells[9] = 7;
        cells[11] = 7;
        cells[16] = 7;
        let mut bytes = [1_u32, 2, 2, 2].map(u32::to_le_bytes).concat();
        bytes.extend(cells.into_iter().flat_map(i16::to_le_bytes));
        let grid = rooms::parse(&bytes).unwrap();
        assert_eq!(first_tile(&grid, 0), None);
        assert_eq!(first_tile(&grid, 8), None);
        assert_eq!(
            first_tile(&grid, 7),
            Some(RoomTile {
                layer: 0,
                x: 1,
                z: 0,
                mask: 0b1010
            })
        );
    }

    #[test]
    fn shell_overlaps_only_a_sector_of_the_room() {
        let polygon = vec![vec![[1.4, 0.1], [1.5, 0.2], [1.6, 0.1]]];
        let tile = RoomTile {
            layer: 0,
            x: 1,
            z: 0,
            mask: 1,
        };
        assert!(tile.covered(&polygon));
        assert!(!RoomTile {
            mask: 0b1110,
            ..tile
        }
        .covered(&polygon));
        assert!(!RoomTile { x: 0, ..tile }.covered(&polygon));
    }
}
