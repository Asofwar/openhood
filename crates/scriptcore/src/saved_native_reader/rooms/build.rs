//! Building queries on the same mounted snapshot as room and route queries.

use anyhow::{Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{self, Walls},
    types,
};

use super::{query, resource, Lot, LotView};
use crate::{route_search::world_lot::LotPoint, save_handles::WALL_QUERY_GRAPH_GROUP};

pub(crate) mod coverage;
pub(crate) mod picking;

pub(crate) fn height_data(load: bool, flag: bool) {
    let Ok(mut readers) = super::READERS.lock() else {
        return;
    };
    let Some(world) = readers.active.as_mut().and_then(|r| r.routing.as_mut()) else {
        return;
    };
    if load {
        world.heightmap.load_related(flag);
    } else {
        world.heightmap.unload_related(flag);
    }
}

fn location(bytes: [u8; 12]) -> ([i32; 2], i32) {
    (
        [0, 4].map(|i| i32::from(bytes[i] as i8)),
        i32::from(bytes[8] as i8),
    )
}

pub(super) fn key(id: u64, type_id: u32, group: u32) -> Tgi {
    Tgi {
        type_id,
        group,
        instance: id,
    }
}

pub(super) fn graph(package: &Package, id: u64, group: u32) -> Result<Option<Walls>> {
    resource(package, key(id, types::LOT_WALL, group))?
        .as_deref()
        .map(lot::parse_walls)
        .transpose()
        .map_err(Into::into)
}

pub(crate) fn foundation(id: u64) -> bool {
    query("World_DoesFoundationExistOnLotImpl", id, |_, package| {
        LotView::read(package, id)
            .context("foundation lot")?
            .deck
            .has_foundation()
            .ok()
            .context("foundation products")
    })
}

pub(crate) fn basement(id: u64, bytes: [u8; 12]) -> bool {
    let ([x, z], level) = location(bytes);
    if level >= 0 {
        return false;
    }
    query("World_HasBasementImpl", id, |_, package| {
        let point = LotPoint {
            x: x as f32,
            y: 0.,
            z: z as f32,
        };
        LotView::read(package, id)
            .context("basement lot")?
            .basement_tile(point, level)
            .ok()
            .context("basement mask")
    })
}

pub(crate) fn solid_floor(id: u64, bytes: [u8; 12]) -> bool {
    let (tile, level) = location(bytes);
    query("World_HasSolidFloorImpl", id, |_, package| {
        LotView::read(package, id)
            .context("floor lot")?
            .solid_tile(tile, level)
            .ok()
            .context("floor support")
    })
}

fn diagonal_at(walls: &Walls, [x, z]: [i32; 2], level: i32) -> bool {
    let [x, z] = [x as f32, z as f32];
    walls.edges.iter().any(|edge| {
        let [a, b] = edge.vertices.map(|k| &walls.vertices[&k]);
        a.floor == level
            && b.floor == level
            && (0..2).all(|axis| {
                let origin = [x, z][axis];
                a.position[axis].min(b.position[axis]) == origin
                    && a.position[axis].max(b.position[axis]) == origin + 1.
            })
    })
}

pub(crate) fn diagonal(id: u64, bytes: [u8; 12]) -> bool {
    let (tile, level) = location(bytes);
    query("World_HasDiagonalWallImpl", id, |_, package| {
        Ok(graph(package, id, WALL_QUERY_GRAPH_GROUP)?
            .is_some_and(|walls| diagonal_at(&walls, tile, level)))
    })
}

// The room manager's fourth graph is not the fourth contiguous slot used by
// the two-point test. The latter can also address the full physical graph.
pub(super) const GRAPHS: [u32; 6] = [
    0x002e_7b1a,
    0x002e_7b1d,
    0x002e_7b1c,
    0x002e_7b1f,
    WALL_QUERY_GRAPH_GROUP,
    0x002e_7b01,
];

fn corner_at(walls: &Walls, point: [f32; 2], level: i32) -> bool {
    let Some((&vertex, _)) = walls
        .vertices
        .iter()
        .find(|(_, v)| v.floor == level && v.position == point)
    else {
        return false;
    };
    let mut bearings = Vec::new();
    for edge in &walls.edges {
        let [a, b] = edge.vertices;
        let end = if a == vertex {
            b
        } else if b == vertex {
            a
        } else {
            continue;
        };
        let [x, z] = walls.vertices[&end].position;
        if [x, z] != point {
            bearings.push((z - point[1]).atan2(x - point[0]));
        }
    }
    bearings.sort_unstable_by(f32::total_cmp);
    bearings.dedup();
    let Some(&first) = bearings.first() else {
        return false;
    };
    bearings.push(first + std::f32::consts::TAU);
    bearings
        .windows(2)
        .any(|pair| pair[1] - pair[0] > 189_f32.to_radians())
}

pub(crate) fn corner(id: u64, bytes: [u8; 12]) -> bool {
    let point = [0, 4].map(|i| i32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as f32);
    let level = i32::from(bytes[8] as i8);
    query("World_IsWallVertexACornerImpl", id, |_, package| {
        Ok(graph(package, id, GRAPHS[2])?.is_some_and(|walls| corner_at(&walls, point, level)))
    })
}

pub(crate) fn between(id: u64, a: [f32; 3], b: [f32; 3], definition: i32) -> bool {
    let Some(&group) = GRAPHS.get(definition as usize) else {
        return false;
    };
    query(
        "World_WallExistsBetweenPointsImpl",
        id,
        |reader, package| {
            let Some(walls) = graph(package, id, group)? else {
                return Ok(false);
            };
            let view = LotView::read(package, id).context("wall lot")?;
            let [p, q] = [a, b].map(|v| view.local(v));
            let level = if view.contains(p) {
                view.nearest_level(p, false)
            } else {
                super::super::lot_queries::with_world(reader, Some(package), |world| {
                    let ground = world.ground_sample([a[0], a[2]], 0, false, false, false)?;
                    view.nearest_level_over_terrain(p, ground)
                })
            }
            .ok()
            .context("wall level")?;
            let line = [[p.x, p.z], [q.x, q.z]];
            Ok(walls.edges.iter().any(|edge| {
                let [a, b] = edge.vertices.map(|k| &walls.vertices[&k]);
                a.floor == level
                    && crate::save_handles::segment_crosses_wall(line, [a.position, b.position])
            }))
        },
    )
}

fn highest_grid(lot: &Lot<'_>, view: &LotView, walls: Option<&Walls>) -> Result<f32> {
    let grid = view.floor_grid().ok().context("height grid")?;
    let [width, depth, layers] = grid.dimensions();
    let top = layers.checked_sub(1).context("empty grid")?;
    let mut highest = f32::MIN;
    for x in 0..width {
        for z in 0..depth {
            highest = highest.max(grid.vertex([x, z], top).context("missing floor vertex")?);
        }
    }
    if let Some(walls) = walls {
        for edge in &walls.edges {
            let ends = edge.vertices.map(|k| &walls.vertices[&k]);
            if ends[0].floor < lot.levels[1] {
                continue;
            }
            for end in ends {
                let h = crate::lot_walls::extended_floor(lot.levels, end.floor, |l| {
                    grid.height(end.position, view.layer(l)?).map(|v| v as f32)
                })
                .context("wall endpoint")?;
                highest = highest.max(h + crate::lot_walls::STOREY);
            }
        }
    }
    Ok(highest)
}

pub(crate) fn highest(id: u64) -> f32 {
    let grid = query("World_GetHighestPointOnLot", id, |_, package| {
        let lot = Lot::read(package, id)?;
        let view = LotView::read(package, id).context("height lot")?;
        let walls = graph(package, id, WALL_QUERY_GRAPH_GROUP)?;
        let h = highest_grid(&lot, &view, walls.as_ref())?;
        Ok(Some((h, -view.local([0.; 3]).y)))
    });
    let Some((base, origin)) = grid else {
        return 0.;
    };
    crate::saved_native_reader::roofs::highest_point(id).map_or(base, |h| h.max(base)) + origin
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::world_lot::tests::lot_package;

    fn walls(points: &[[f32; 2]]) -> Walls {
        Walls {
            grid_size: [3, 3],
            kind: 0,
            vertices: points
                .iter()
                .enumerate()
                .map(|(i, &position)| (i as u32, lot::WallVertex { position, floor: 1 }))
                .collect(),
            labels: vec![0],
            edges: (1..points.len() as u32)
                .map(|id| lot::WallEdge {
                    id,
                    vertices: [0, id],
                    labels: [0, 0],
                })
                .collect(),
        }
    }

    #[test]
    fn end_or_outside_bend_but_not_a_straight_run_or_a_tee() {
        let p = [1., 1.];
        let a = [2., 1.];
        let b = [1., 2.];
        let c = [0., 1.];
        assert!(corner_at(&walls(&[p, a]), p, 1));
        assert!(corner_at(&walls(&[p, a, b]), p, 1));
        assert!(!corner_at(&walls(&[p, a, c]), p, 1));
        assert!(!corner_at(&walls(&[p, a, b, c]), p, 1));
        assert!(!corner_at(&walls(&[p, a, b]), p, 0));
        assert!(diagonal_at(&walls(&[p, [0., 2.]]), [0, 1], 1));
        assert!(!diagonal_at(&walls(&[p, a]), [1, 1], 1));
    }

    #[test]
    fn signed_tiles_and_unmasked_finish_are_distinct_from_placement() -> Result<()> {
        assert_eq!(
            location([255, 1, 0, 0, 2, 5, 0, 0, 254, 0, 0, 0]),
            ([-1, 2], -2)
        );
        let package = lot_package(17., [0, 0]);
        let lot = Lot::read(&package, 0x77)?;
        let v = LotView::read(&package, 0x77).unwrap();
        assert_eq!(v.solid_tile([1, 1], 0), Ok(true));
        assert_eq!(v.solid_tile([2, 1], 0), Ok(false));
        assert_eq!(v.solid_tile([0, 0], 1), Ok(true));
        assert_eq!(v.solid_tile([1, 1], 1), Ok(false));
        assert_eq!(highest_grid(&lot, &v, None)?, 3.);
        let roofless = walls(&[[0., 0.], [1., 0.]]);
        assert_eq!(highest_grid(&lot, &v, Some(&roofless))?, 6.);
        Ok(())
    }
}
