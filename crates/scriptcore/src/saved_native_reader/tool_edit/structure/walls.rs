//! The complete structural graph has a companion edge table. Separately,
//! the room manager reads subsets for its three saved room definitions.

use super::{bytes, ensure, lot, types, BTreeMap, BTreeSet, Context, Result, Tgi, Workspace};
use crate::save_handles::WALL_QUERY_GRAPH_GROUP as MAIN;

#[derive(Clone, Copy)]
pub(super) struct Segment {
    pub(super) a: [i32; 2],
    pub(super) b: [i32; 2],
    pub(super) floor: i32,
    pub(super) product: Option<Tgi>,
}

impl Workspace {
    pub(in crate::saved_native_reader::tool_edit) fn nearest_wall(
        &self,
        at: [f32; 2],
        level: i32,
    ) -> Result<([i32; 2], [i32; 2], Tgi)> {
        let raw =
            bytes(&self.package, self.key(types::LOT_WALL, MAIN))?.context("missing wall graph")?;
        let graph = lot::parse_walls(&raw)?;
        let raw = bytes(
            &self.package,
            self.key(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf),
        )?
        .context("missing wall attributes")?;
        let rows = lot::parse_wall_edge_attributes(&raw)?;
        let keys = lot::parse_key_table(&self.key_data)?;
        graph
            .edges
            .iter()
            .filter_map(|edge| {
                let [a, b] = edge.vertices.map(|id| &graph.vertices[&id]);
                if a.floor != level || b.floor != level {
                    return None;
                }
                let [dx, dz] = [b.position[0] - a.position[0], b.position[1] - a.position[1]];
                let square = dx * dx + dz * dz;
                if square == 0. {
                    return None;
                }
                let [x, z] = [at[0] - a.position[0], at[1] - a.position[1]];
                let t = ((x * dx + z * dz) / square).clamp(0., 1.);
                let distance = (x - dx * t).hypot(z - dz * t);
                if distance > 0.5 {
                    return None;
                }
                let product = *keys.keys.get(&rows.get(&edge.id)?.metadata)?;
                let [a, b] = [a, b].map(|vertex| vertex.position.map(|n| n.round() as i32));
                Some((distance, (a, b, product)))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|p| p.1)
            .context("no wall at pick")
    }

    pub(in crate::saved_native_reader::tool_edit) fn wall(
        &mut self,
        a: [i32; 2],
        b: [i32; 2],
        floor: i32,
        product: Option<Tgi>,
    ) -> Result<()> {
        self.layer(floor)?;
        for [x, z] in [a, b] {
            ensure!(
                x >= 0 && z >= 0 && x as u32 <= self.size[0] && z as u32 <= self.size[1],
                "wall outside lot"
            );
        }
        let [dx, dz] = [b[0] - a[0], b[1] - a[1]];
        ensure!(dx == 0 || dz == 0 || dx.abs() == dz.abs(), "wall direction");
        let step = [dx.signum(), dz.signum()];
        let mut start = a;
        for _ in 0..dx.abs().max(dz.abs()) {
            let end = [start[0] + step[0], start[1] + step[1]];
            self.walls.push(Segment {
                a: start,
                b: end,
                floor,
                product,
            });
            start = end;
        }
        Ok(())
    }

    pub(in crate::saved_native_reader::tool_edit) fn post(
        &mut self,
        at: [i32; 2],
        floor: i32,
        product: Tgi,
    ) -> Result<()> {
        self.wall(at, at, floor, Some(product))?;
        self.posts.push((floor, at, product));
        self.walls.push(Segment {
            a: at,
            b: at,
            floor,
            product: Some(product),
        });
        Ok(())
    }

    pub(super) fn finish_walls(&mut self) -> Result<()> {
        let attributes_key = self.key(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf);
        let mut attributes = lot::parse_wall_edge_attributes(self.stream(attributes_key)?)?;
        for (group, definition) in [
            (MAIN, None),
            (0x002e_7b1a, Some(0)),
            (0x002e_7b1c, Some(2)),
            (0x002e_7b1d, Some(1)),
        ] {
            let graph_key = self.key(types::LOT_WALL, group);
            let Some(raw) = bytes(&self.package, graph_key)? else {
                ensure!(group != MAIN, "missing wall graph");
                continue;
            };
            let mut graph = lot::parse_walls(&raw)?;
            let mut changed = BTreeSet::new();
            let mut next_vertex = next_id(&raw, 20, graph.vertices.keys().copied())?;
            let mut next_edge = next_id(&raw, 24, graph.edges.iter().map(|e| e.id))?;
            let mut by_vertex = graph
                .vertices
                .iter()
                .filter_map(|(&id, v)| {
                    let point = v.position.map(|x| x as i32);
                    (point.map(|n| n as f32) == v.position).then_some(((v.floor, point), id))
                })
                .collect::<BTreeMap<_, _>>();
            let mut vertex = |graph: &mut lot::Walls, level: i32, point: [i32; 2]| -> Result<u32> {
                if let Some(&id) = by_vertex.get(&(level, point)) {
                    return Ok(id);
                }
                let id = next_vertex;
                next_vertex = next_vertex
                    .checked_add(1)
                    .context("wall vertex IDs exhausted")?;
                by_vertex.insert((level, point), id);
                graph.vertices.insert(
                    id,
                    lot::WallVertex {
                        floor: level,
                        position: point.map(|x| x as f32),
                    },
                );
                Ok(id)
            };
            for index in 0..self.walls.len() {
                let Segment {
                    a,
                    b,
                    floor,
                    product,
                } = self.walls[index];
                let is_fence =
                    product.is_some_and(|key| key.type_id == oh_formats::objd::build::FENCE);
                if is_fence && matches!(definition, Some(0 | 1)) {
                    continue;
                }
                let existing = graph.edges.iter().position(|edge| {
                    let [first, second] = edge.vertices.map(|id| &graph.vertices[&id]);
                    let matches = |v: &lot::WallVertex, at: [i32; 2]| {
                        v.floor == floor && v.position == at.map(|n| n as f32)
                    };
                    (matches(first, a) && matches(second, b))
                        || (matches(first, b) && matches(second, a))
                });
                match (product, existing) {
                    (None, Some(position)) => {
                        let old = graph.edges.remove(position);
                        if definition.is_none() {
                            attributes.remove(&old.id);
                        }
                        changed.insert(floor);
                    }
                    (Some(product), Some(position)) if definition.is_none() => {
                        let id = graph.edges[position].id;
                        let metadata = self.ordinal(product)?;
                        if let Some(row) = attributes.get_mut(&id) {
                            row.metadata = metadata;
                        }
                    }
                    (Some(product), None) => {
                        let first = vertex(&mut graph, floor, a)?;
                        if a == b {
                            changed.insert(floor);
                            continue;
                        }
                        let second = vertex(&mut graph, floor, b)?;
                        let edge = next_edge;
                        next_edge = next_edge
                            .checked_add(1)
                            .context("wall edge IDs exhausted")?;
                        graph.edges.push(lot::WallEdge {
                            id: edge,
                            vertices: [first, second],
                            labels: [0, 0],
                        });
                        if definition.is_none() {
                            let metadata = self.ordinal(product)?;
                            attributes.insert(
                                edge,
                                lot::WallEdgeAttributes {
                                    metadata,
                                    sides: [0; 2],
                                },
                            );
                        }
                        changed.insert(floor);
                    }
                    _ => {}
                }
            }
            if group == MAIN {
                self.finish_posts(&graph, &attributes)?;
            }
            if changed.is_empty() {
                continue;
            }
            if let Some(definition) = definition {
                self.update_rooms(definition, &mut graph, &changed)?;
            }
            if !graph.labels.contains(&0) {
                graph.labels.push(0);
            }
            let encoded = encode(&raw, &graph, next_vertex, next_edge)?;
            self.streams.insert(graph_key, encoded);
        }
        let data = self.stream(attributes_key)?;
        data.truncate(4);
        data.extend(u32::try_from(attributes.len())?.to_le_bytes());
        for (edge, row) in attributes {
            data.extend(edge.to_le_bytes());
            data.extend(row.metadata.to_le_bytes());
            for side in row.sides {
                data.extend(side.to_le_bytes());
            }
        }
        Ok(())
    }
}

pub(super) fn next_id(bytes: &[u8], offset: usize, ids: impl Iterator<Item = u32>) -> Result<u32> {
    let saved = u32::from_le_bytes(bytes[offset..offset + 4].try_into()?);
    Ok(if let Some(highest) = ids.max() {
        saved.max(highest.checked_add(1).context("wall ID overflow")?)
    } else {
        saved
    })
}

pub(super) fn encode(raw: &[u8], graph: &lot::Walls, vertices: u32, edges: u32) -> Result<Vec<u8>> {
    let mut output = raw[..20].to_vec();
    output.extend(vertices.to_le_bytes());
    output.extend(edges.to_le_bytes());
    output.extend(u32::try_from(graph.vertices.len())?.to_le_bytes());
    for (&id, vertex) in &graph.vertices {
        output.extend(id.to_le_bytes());
        for n in vertex.position {
            output.extend(n.to_le_bytes());
        }
        output.extend(vertex.floor.to_le_bytes());
    }
    output.extend(u32::try_from(graph.labels.len())?.to_le_bytes());
    for label in &graph.labels {
        output.extend(label.to_le_bytes());
    }
    output.extend(u32::try_from(graph.edges.len())?.to_le_bytes());
    for edge in &graph.edges {
        output.extend(edge.id.to_le_bytes());
        for (vertex, label) in edge.vertices.into_iter().zip(edge.labels) {
            output.extend(vertex.to_le_bytes());
            output.extend(label.to_le_bytes());
        }
    }
    Ok(output)
}
