use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use glam::Vec2;
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, lot::room_grid, types};
use oh_vfs::Vfs;
use oh_world::lot::{GridRect, LotSpec, RoomSpec, WallSpec};
use oh_world::lot_lighting::{cell_rooms, LightingCell, LightingRoof};
use oh_world::lot_lighting_job::LevelInput;

use super::resource;
use super::room_lights::{self, RoomLights};
use super::wall_lighting::{self, WallLighting};
use crate::lot_data::structures::WallSide;

pub(in crate::lot_data) struct RoomMembership {
    size: [u32; 2],
    cells: BTreeMap<u32, Vec<u16>>,
    pub(in crate::lot_data) wall_cutaways: BTreeMap<u32, WallSide>,
    /// Room lighting input, finished once the catalog is available.
    pub(in crate::lot_data) lighting: RoomLighting,
}

/// Solver inputs per lot level before the wall graph writes its walls.
pub(in crate::lot_data) struct RoomLighting {
    levels: Vec<LevelInput>,
    /// Sunny rooms (`mSunnyRoomIDs`).
    sunny: BTreeSet<u32>,
    walls: std::result::Result<WallLighting, String>,
    /// Lit objects, set once the objects are read.
    lights: Option<RoomLights>,
}

impl RoomLighting {
    /// Sets the lot's lit objects.
    pub(in crate::lot_data) fn set_lights(&mut self, lights: RoomLights) {
        self.lights = Some(lights);
    }

    /// Writes the wall graph's walls into the solver cells, resolving each
    /// edge's catalog wall in the lot package and then in `vfs`. `roofs`
    /// are the lot's roofs for the `Attic` check, `None` when they could
    /// not be read. Returns the solver inputs, the sunny rooms and issues
    /// for everything that made the wall input inexact.
    pub(in crate::lot_data) fn finish(
        self,
        vfs: Option<&Vfs>,
        roofs: Option<&[LightingRoof]>,
    ) -> (Vec<LevelInput>, BTreeSet<u32>, Vec<String>) {
        let mut levels = self.levels;
        let issues = match &self.walls {
            Ok(walls) => walls
                .apply(&mut levels, roofs, |key| match vfs {
                    Some(vfs) => wall_lighting::installed_wall(vfs, key),
                    None => wall_lighting::Lookup::Missing,
                })
                .issues(),
            Err(error) => vec![format!("Room lighting walls: {error}")],
        };
        let mut issues = issues;
        match &self.lights {
            Some(lights) => issues.extend(
                lights
                    .apply(
                        &mut levels,
                        &self.sunny,
                        |key| match vfs {
                            Some(vfs) => room_lights::installed_lights(vfs, key),
                            None => room_lights::Lookup::Missing,
                        },
                        |key| vfs.and_then(|vfs| room_lights::installed_slots(vfs, key)),
                    )
                    .issues(),
            ),
            None => issues.push("Room lighting: object lights were not read".into()),
        }
        (levels, self.sunny, issues)
    }
}

pub(super) fn read(
    package: &Package,
    key: Tgi,
    spec: &mut LotSpec,
    wall_labels: &BTreeMap<u32, [u32; 2]>,
    (heights, lowest_level): (&lot::HeightGrid<'_>, i32),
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
    let lighting = RoomLighting {
        levels: lighting_levels(&grid, spec, heights, lowest_level),
        sunny: index.exterior.iter().map(|&id| u32::from(id)).collect(),
        walls: wall_lighting::read(package, key).map_err(|error| format!("{error:#}")),
        lights: None,
    };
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
        lighting,
    };
    membership.assign(spec);
    Ok(membership)
}

/// The lighting solver of each lot level: a tile per cell with the rooms
/// of its four quarters and the floor height of its corner vertex. The
/// wall bits come later from the wall graph ([`RoomLighting::finish`]).
fn lighting_levels(
    grid: &room_grid::RoomGrid<'_>,
    spec: &LotSpec,
    heights: &lot::HeightGrid<'_>,
    lowest_level: i32,
) -> Vec<LevelInput> {
    let [width, depth] = grid.size;
    let mut out = Vec::new();
    for level in &spec.levels {
        if level.id >= grid.levels {
            continue;
        }
        let mut cells = Vec::with_capacity((width * depth) as usize);
        for z in 0..depth {
            for x in 0..width {
                cells.push(grid.cell(level.id, x, z).map(|labels| LightingCell {
                    rooms: cell_rooms(labels),
                    masks: [0; 7],
                    height: heights.sample(level.id, x, z).unwrap_or(0.0),
                }));
            }
        }
        out.push(LevelInput {
            level: lowest_level + level.id as i32,
            size: grid.size,
            cells,
            matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]],
            origin_y: 0.0,
            lights: BTreeMap::new(),
            occluders: Vec::new(),
            clusters: BTreeMap::new(),
        });
    }
    out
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
            lighting: RoomLighting {
                levels: Vec::new(),
                sunny: BTreeSet::new(),
                walls: Err(String::new()),
                lights: None,
            },
        };
        assert_eq!(rooms.room_at(0, [0.5, 1.]), Some(1));
        assert_eq!(rooms.room_at(0, [0.99999, 1.]), None);
        assert_eq!(rooms.room_at(0, [0., 0.5]), None);
        assert_eq!(rooms.room_at(0, [1.5, 0.5]), Some(2));
        assert_eq!(rooms.room_at(1, [1.5, 0.5]), None);
    }
}
