use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use glam::Vec2;
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, lot::room_grid, types};
use oh_world::lot::{GridRect, LotSpec, RoomSpec, WallSpec};

use super::resource;
use crate::lot_data::structures::WallSide;

pub(in crate::lot_data) struct RoomMembership {
    size: [u32; 2],
    cells: BTreeMap<u32, Vec<u16>>,
    pub(in crate::lot_data) wall_cutaways: BTreeMap<u32, WallSide>,
}

pub(super) fn read(
    package: &Package,
    key: Tgi,
    spec: &mut LotSpec,
    wall_labels: &BTreeMap<u32, [u32; 2]>,
) -> Result<RoomMembership> {
    let index = room_grid::parse_index(&resource(
        package,
        Tgi {
            group: room_grid::INDEX_GROUP,
            ..lot::companion_key(key, types::ROOM_INDEX)
        },
    )?)?;
    let active: BTreeSet<_> = index.large.iter().copied().collect();
    ensure!(
        active.len() == index.large.len() && !active.contains(&0),
        "room index contains a duplicate or exterior ID"
    );
    let raw = resource(
        package,
        Tgi {
            group: room_grid::GROUP,
            ..lot::companion_key(key, types::LOT_GRID)
        },
    )?;
    let grid = room_grid::parse(&raw)?;
    ensure!(grid.size == spec.size, "room grid does not match the lot");
    let [width, depth] = grid.size;
    let mut rooms = BTreeMap::<u16, RoomSpec>::new();
    let mut cells = BTreeMap::new();
    for level in &spec.levels {
        if level.id >= grid.levels {
            continue;
        }
        let mut ids = Vec::with_capacity((width * depth) as usize);
        for x in 0..width {
            for z in 0..depth {
                let ids_in_cell = grid.cell(level.id, x, z).context("missing room cell")?;
                for id in ids_in_cell.into_iter().filter(|id| active.contains(id)) {
                    let room = rooms.entry(id).or_insert(RoomSpec {
                        id: u32::from(id),
                        level: level.id,
                        bounds: GridRect {
                            min: [x, z],
                            max: [x + 1, z + 1],
                        },
                    });
                    ensure!(room.level == level.id, "room {id} spans multiple levels");
                    room.bounds.min[0] = room.bounds.min[0].min(x);
                    room.bounds.min[1] = room.bounds.min[1].min(z);
                    room.bounds.max[0] = room.bounds.max[0].max(x + 1);
                    room.bounds.max[1] = room.bounds.max[1].max(z + 1);
                }
                let id = ids_in_cell[0];
                ids.push(if ids_in_cell == [id; 4] && active.contains(&id) {
                    id
                } else {
                    0
                });
            }
        }
        cells.insert(level.id, ids);
    }
    ensure!(
        rooms.len() == active.len(),
        "active rooms are missing in the supported grid levels"
    );
    spec.rooms = rooms.into_values().collect();
    let exterior: BTreeSet<_> = index.exterior.into_iter().collect();
    let wall_cutaways = spec
        .walls
        .iter()
        .filter_map(|wall| {
            let labels = *wall_labels.get(&wall.id)?;
            let side = exterior_wall_side(&grid, wall, labels, &exterior)?;
            Some((wall.id, side))
        })
        .collect();
    let membership = RoomMembership {
        size: grid.size,
        cells,
        wall_cutaways,
    };
    membership.assign(spec);
    Ok(membership)
}

fn exterior_wall_side(
    grid: &room_grid::RoomGrid<'_>,
    wall: &WallSpec,
    labels: [u32; 2],
    exterior: &BTreeSet<u16>,
) -> Option<WallSide> {
    let [front, back] = [
        u16::try_from(labels[0]).ok()?,
        u16::try_from(labels[1]).ok()?,
    ];
    let from = Vec2::from_array(wall.from.map(|value| value as f32));
    let to = Vec2::from_array(wall.to.map(|value| value as f32));
    let along = to - from;
    if along.abs().element_sum() != 1. {
        return None;
    }
    let center = (from + to) * 0.5;
    let offset = along.perp() * 0.25;
    let room_at = |point: Vec2| {
        if point.cmplt(Vec2::ZERO).any()
            || point
                .cmpge(Vec2::from_array(grid.size.map(|value| value as f32)))
                .any()
        {
            return Some(0);
        }
        let [x, z] = point.to_array().map(|value| value.floor() as u32);
        let ids = grid.cell(wall.level, x, z)?;
        (ids == [ids[0]; 4]).then_some(ids[0])
    };
    if room_at(center + offset) != Some(front) || room_at(center - offset) != Some(back) {
        return None;
    }
    match (exterior.contains(&front), exterior.contains(&back)) {
        (true, false) => Some(WallSide::Front),
        (false, true) => Some(WallSide::Back),
        _ => None,
    }
}

impl RoomMembership {
    pub(in crate::lot_data) fn assign(&self, spec: &mut LotSpec) {
        let levels: BTreeMap<_, _> = spec
            .levels
            .iter()
            .map(|level| (level.id, level.elevation))
            .collect();
        for object in &mut spec.objects {
            object.room = None;
            let Some(&floor) = levels.get(&object.level) else {
                continue;
            };
            let [x, y, z] = object.position;
            // Placement imports may retain level zero for objects above the supported floor.
            if levels
                .values()
                .any(|&upper| upper > floor && floor + y >= upper)
            {
                continue;
            }
            object.room = self.room_at(object.level, [x / spec.cell_size, z / spec.cell_size]);
        }
    }

    fn room_at(&self, level: u32, [x, z]: [f32; 2]) -> Option<u32> {
        let cells = self.cells.get(&level)?;
        let xs = touching_cells(x, self.size[0])?;
        let zs = touching_cells(z, self.size[1])?;
        let at = |x, z| cells[(x * self.size[1] + z) as usize];
        let room = at(xs[0], zs[0]);
        (room != 0
            && xs
                .into_iter()
                .all(|x| zs.into_iter().all(|z| at(x, z) == room)))
        .then_some(u32::from(room))
    }
}

fn touching_cells(point: f32, side: u32) -> Option<[u32; 2]> {
    if !(0. ..side as f32).contains(&point) {
        return None;
    }
    let edge = point.round();
    if (point - edge).abs() < 0.0001 {
        let edge = edge as u32;
        (edge > 0 && edge < side).then(|| [edge - 1, edge])
    } else {
        Some([point.floor() as u32; 2])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_placement_on_a_grid_line_requires_matching_room_ids() {
        let rooms = RoomMembership {
            size: [2, 2],
            cells: BTreeMap::from([(0, vec![1, 1, 2, 2])]),
            wall_cutaways: BTreeMap::new(),
        };
        assert_eq!(rooms.room_at(0, [0.5, 1.]), Some(1));
        assert_eq!(rooms.room_at(0, [0.99999, 1.]), None);
        assert_eq!(rooms.room_at(0, [0., 0.5]), None);
        assert_eq!(rooms.room_at(0, [1.5, 0.5]), Some(2));
        assert_eq!(rooms.room_at(1, [1.5, 0.5]), None);
    }
}
