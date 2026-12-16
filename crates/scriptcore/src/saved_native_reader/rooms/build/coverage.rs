//! Fraction of the directed wall contour with a non-default finish.

use std::collections::BTreeMap;

use anyhow::{ensure, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    catalog_wall,
    lot::{self, Walls},
    types,
};

use super::super::finishes::catalog_resource;
use super::{graph, key, query, resource, GRAPHS, WALL_QUERY_GRAPH_GROUP};

type Segment = [([u32; 2], i32); 2];

fn segment(walls: &Walls, ends: [u32; 2]) -> Segment {
    ends.map(|v| {
        let p = &walls.vertices[&v];
        (p.position.map(f32::to_bits), p.floor)
    })
}

// Follow the label on the left, including both faces of dead-end partitions.
// A disconnected island carrying the same label is a different contour.
fn contour(walls: &Walls, label: u32) -> Result<Vec<Segment>> {
    let mut outgoing = BTreeMap::<u32, Vec<u32>>::new();
    let mut first = None;
    for edge in &walls.edges {
        for side in 0..2 {
            if edge.labels[side] == label {
                let a = edge.vertices[side];
                let b = edge.vertices[1 - side];
                first.get_or_insert([a, b]);
                outgoing.entry(a).or_default().push(b);
            }
        }
    }
    let Some(start) = first else {
        return Ok(Vec::new());
    };
    let mut cursor = start;
    let mut sides = Vec::new();
    loop {
        let [a, b] = cursor;
        sides.push(segment(walls, cursor));
        let Some(choices) = outgoing.get(&b) else {
            break;
        };
        let [x, z] = walls.vertices[&b].position;
        let [ax, az] = walls.vertices[&a].position;
        let [dx, dz] = [x - ax, z - az];
        let turn = |v: u32| {
            if v == a {
                return f32::NEG_INFINITY;
            }
            let [vx, vz] = walls.vertices[&v].position;
            let [ex, ez] = [vx - x, vz - z];
            (dx * ez - dz * ex).atan2(dx * ex + dz * ez)
        };
        let Some(&next) = choices
            .iter()
            .max_by(|&&p, &&q| turn(p).total_cmp(&turn(q)))
        else {
            break;
        };
        cursor = [b, next];
        if cursor == start {
            break;
        }
        ensure!(sides.len() < 2 * walls.edges.len(), "cyclic wall contour");
    }
    Ok(sides)
}

fn fraction(package: &Package, id: u64, label: u32, group: u32) -> Result<f32> {
    let Some(rooms) = graph(package, id, group)? else {
        return Ok(0.);
    };
    let sides = contour(&rooms, label)?;
    if sides.is_empty() {
        return Ok(0.);
    }
    let Some(walls) = graph(package, id, WALL_QUERY_GRAPH_GROUP)? else {
        return Ok(0.);
    };
    let Some(edges) = resource(package, key(id, types::LOT_WALL_ATTRIBUTES, 0x002f_dacf))? else {
        return Ok(0.);
    };
    let edges = lot::parse_wall_edge_attributes(&edges)?;
    let Some(keys) = resource(package, key(id, types::LOT_KEYS, 0))? else {
        return Ok(0.);
    };
    let keys = lot::parse_key_table(&keys)?.keys;
    let Some(finishes) = resource(package, key(id, 0xf12e_5e12, 0x002e_7df7))? else {
        return Ok(0.);
    };
    let palette = lot::parse_wall_finish_palette(&finishes)?;
    let mut index = BTreeMap::new();
    for edge in &walls.edges {
        if let Some(row) = edges.get(&edge.id) {
            let [a, b] = segment(&walls, edge.vertices);
            index.insert([a, b], (row.metadata, row.sides[0]));
            index.insert([b, a], (row.metadata, row.sides[1]));
        }
    }
    let mut products = BTreeMap::<Tgi, Option<Option<Tgi>>>::new();
    let (mut covered, mut total) = (0u32, 0u32);
    for side in sides {
        let Some(&(product, finish)) = index.get(&side) else {
            continue;
        };
        let Some(&product) = keys
            .get(&product)
            .filter(|k| k.type_id == catalog_wall::TYPE)
        else {
            continue;
        };
        if let std::collections::btree_map::Entry::Vacant(slot) = products.entry(product) {
            let bytes = match resource(package, product)? {
                Some(data) => Some(data),
                None => catalog_resource(product)?,
            };
            slot.insert(
                bytes
                    .as_deref()
                    .map(catalog_wall::default_finish)
                    .transpose()?,
            );
        }
        let Some(original) = products[&product] else {
            continue;
        };
        total += 1;
        let installed = palette
            .get(&finish)
            .and_then(|p| keys.get(&p.key_ordinals[0]))
            .copied();
        if installed.is_some_and(|k| k.type_id != 0 || k.group != 0 || k.instance != 0)
            && installed != original
        {
            covered += 1;
        }
    }
    Ok(if total == 0 {
        0.
    } else {
        covered as f32 / total as f32
    })
}

pub(crate) fn ratio(id: u64, room: i32, definition: i32) -> f32 {
    query("World_GetPercentageOfWallsCoveredImpl", id, |_, package| {
        let group = match definition {
            0..=2 => GRAPHS[definition as usize],
            3 => GRAPHS[5],
            _ => return Ok(Some(0.)),
        };
        fraction(package, id, i32::from(room as i16) as u32, group).map(Some)
    })
    .unwrap_or(-1.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_first_contour_including_a_two_sided_partition() -> Result<()> {
        let points = [
            [0., 0.],
            [2., 0.],
            [2., 2.],
            [0., 2.],
            [1., 1.],
            [4., 0.],
            [5., 0.],
        ];
        let walls = Walls {
            grid_size: [6, 3],
            kind: 5,
            labels: vec![0, 6],
            vertices: points
                .into_iter()
                .enumerate()
                .map(|(i, position)| {
                    (
                        i as u32,
                        lot::WallVertex {
                            position,
                            floor: -1,
                        },
                    )
                })
                .collect(),
            edges: [
                ([0, 1], [6, 0]),
                ([2, 1], [0, 6]),
                ([2, 3], [6, 0]),
                ([3, 0], [6, 0]),
                ([2, 4], [6, 6]),
                ([5, 6], [6, 6]),
            ]
            .into_iter()
            .enumerate()
            .map(|(id, (vertices, labels))| lot::WallEdge {
                id: id as u32,
                vertices,
                labels,
            })
            .collect(),
        };
        assert_eq!(
            contour(&walls, 6)?,
            [[0, 1], [1, 2], [2, 4], [4, 2], [2, 3], [3, 0]].map(|ends| segment(&walls, ends))
        );
        assert!(contour(&walls, 7)?.is_empty());
        Ok(())
    }
}
