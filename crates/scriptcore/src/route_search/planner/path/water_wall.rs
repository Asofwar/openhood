//! Walls ignored by the obstacle recovery pass.

use oh_dbpf::{Package, Tgi};
use oh_formats::{catalog_wall, lot, types};

use super::{PlanPoint, Unsupported};

fn tile_side(a: &lot::WallVertex, b: &lot::WallVertex, point: PlanPoint) -> bool {
    let level = point.level as i8 as i32;
    if a.floor != level || b.floor != level {
        return false;
    }
    let tile = [point.x, point.z].map(|v| v.floor() as i32 as i8 as f32);
    let at_corner = |vertex: &lot::WallVertex| {
        (0..2).all(|axis| {
            let c = vertex.position[axis];
            c == tile[axis] || c == tile[axis] + 1.0
        })
    };
    let [x, z] = a.position;
    let [u, v] = b.position;
    at_corner(a) && at_corner(b) && ((x == u) != (z == v))
}

/// Looks up the four sides of the obstacle tile in the primary wall graph.
/// The level and tile axes are signed bytes in the wall query.
pub(crate) fn water_wall(
    package: &Package,
    id: u64,
    local: PlanPoint,
) -> Result<bool, Unsupported> {
    let read = |type_id, group| {
        let key = Tgi {
            type_id,
            group,
            instance: id,
        };
        let entry = package
            .entries()
            .iter()
            .find(|row| row.tgi == key)
            .ok_or(Unsupported)?;
        package.read(entry).map_err(|_| Unsupported)
    };
    let graph = lot::parse_walls(&read(types::LOT_WALL, 0x002e_7b1e)?).map_err(|_| Unsupported)?;
    let mut sides = graph
        .edges
        .iter()
        .filter(|edge| {
            let [a, b] = edge.vertices.map(|v| &graph.vertices[&v]);
            tile_side(a, b, local)
        })
        .peekable();
    if sides.peek().is_none() {
        return Ok(false);
    }
    let attributes =
        lot::parse_wall_edge_attributes(&read(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf)?)
            .map_err(|_| Unsupported)?;
    let bytes = read(types::LOT_KEYS, 0)?;
    let keys = lot::parse_key_table(&bytes).map_err(|_| Unsupported)?;
    Ok(sides.any(|edge| {
        let key = attributes
            .get(&edge.id)
            .and_then(|a| keys.keys.get(&a.metadata));
        matches!(
            key,
            Some(Tgi {
                type_id: catalog_wall::TYPE,
                group: 0,
                instance: catalog_wall::POOL | catalog_wall::FOUNTAIN
            })
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::super::{water_wall, PlanPoint};
    use super::{catalog_wall, types, Package, Tgi};

    fn words(out: &mut Vec<u8>, values: impl IntoIterator<Item = u32>) {
        out.extend(values.into_iter().flat_map(u32::to_le_bytes));
    }

    fn package(instance: u64, group: u32, end: [f32; 2]) -> Package {
        let mut writer = oh_dbpf::PackageWriter::new();
        let mut add = |type_id, group, bytes: &[u8]| {
            writer
                .add(
                    Tgi {
                        type_id,
                        group,
                        instance: 3,
                    },
                    bytes,
                    false,
                )
                .unwrap()
        };
        let mut graph = Vec::new();
        words(&mut graph, [1, 0, 4, 4, 0, 0, 0, 2]);
        for (id, [x, z]) in [(1, [1.0_f32, 1.0]), (2, end)] {
            words(&mut graph, [id, x.to_bits(), z.to_bits(), (-1_i32) as u32]);
        }
        words(&mut graph, [1, 0, 1, 9, 1, 0, 2, 0]);
        add(types::LOT_WALL, 0x002e_7b1e, &graph);
        let mut edges = Vec::new();
        words(&mut edges, [4, 1, 9, 2]);
        edges.extend([0; 2]);
        add(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf, &edges);
        let mut keys = vec![3, 0, 0];
        words(&mut keys, [1, catalog_wall::TYPE, group]);
        keys.extend(instance.to_le_bytes());
        keys.extend(2_u16.to_le_bytes());
        add(types::LOT_KEYS, 0, &keys);
        Package::from_bytes(writer.finish().unwrap()).unwrap()
    }

    #[test]
    fn shared_pool_edges_belong_to_both_tiles_but_only_one_floor() {
        let check = |key, group, end, x, level| {
            water_wall(&package(key, group, end), 3, PlanPoint { x, z: 1.5, level })
        };
        for key in [catalog_wall::POOL, catalog_wall::FOUNTAIN] {
            for x in [0.5, 1.0, 1.99] {
                assert_eq!(check(key, 0, [1.0, 2.0], x, -1), Ok(true));
            }
            assert_eq!(check(key, 0, [1.0, 2.0], 2.0, -1), Ok(false));
            assert_eq!(check(key, 0, [1.0, 2.0], 1.5, 0), Ok(false));
            assert_eq!(check(key, 1, [1.0, 2.0], 1.5, -1), Ok(false));
            assert_eq!(check(key, 0, [2.0, 2.0], 1.5, -1), Ok(false));
        }
        assert_eq!(
            check(catalog_wall::PLATFORM, 0, [1.0, 2.0], 1.5, -1),
            Ok(false)
        );
    }
}
