//! Gather and score visible vertices of the tiled world routing graph.

use oh_formats::world_routing::Graph;

use crate::{road_network::quick_sort, route_plan::Unsupported};

use super::{
    super::{connectivity::LotConnectivity, lot_entry::waypoint_xz, path::Waypoint},
    add, distance, dot, sub, unit, Components, Point, UpdatedExits,
};

const EXCLUDED_SCORE: f32 = 1e8;

pub(super) struct StreetGraph<'a> {
    pub(super) graph: &'a Graph,
    pub(super) components: &'a Components,
    pub(super) extents: [f32; 4],
    pub(super) changes: &'a UpdatedExits,
}

/// A rebuilt exterior replaces the old access bit in either direction.
pub(super) fn exit_changes<'a>(
    lots: impl IntoIterator<Item = &'a LotConnectivity>,
    components: &Components,
) -> Result<UpdatedExits, Unsupported> {
    let mut changes = UpdatedExits::new();
    for lot in lots.into_iter().filter(|lot| lot.exits_refreshed) {
        for &key in lot.edge_waypoints.keys() {
            let tile = (key >> 16) as u16;
            let local = key as u16;
            // The graph can lack the vertex of an exit.
            let Ok(vertex) = components.dense([tile, local]) else {
                continue;
            };
            if let Some((_, blocked)) = lot.refreshed_exit(tile, local) {
                changes.insert(vertex, blocked);
            }
        }
    }
    Ok(changes)
}

#[derive(Clone, Copy)]
pub(super) struct Query {
    pub(super) from: Point,
    pub(super) to: Point,
    pub(super) flags: u32,
    pub(super) ignore_lot: bool,
}

struct Candidate {
    key: Waypoint,
    point: Point,
    kind: u16,
}

fn squared(a: Point, b: Point) -> f32 {
    let d = sub(a, b);
    dot(d, d)
}

impl Query {
    fn admits(self, kind: u16) -> bool {
        if kind == 17 || self.flags & 0x4000 != 0 && kind != 19 {
            return false;
        }
        let mode = self.flags & 7;
        if mode & 5 != 0 {
            !matches!(kind, 5 | 8 | 11 | 14)
        } else if mode == 2 {
            matches!(kind, 5 | 8 | 11 | 13)
        } else {
            mode == 0 || kind != 14
        }
    }

    /// Sort by origin distance, then reconsider only the leading six.
    /// The second sort uses the target's Z and the origin's X.
    fn ranked(self, candidates: &[Candidate]) -> Vec<usize> {
        let mut valid = 0;
        let mut scores: Vec<_> = candidates
            .iter()
            .map(|c| {
                if self.ignore_lot && matches!(c.kind, 1 | 2 | 21) {
                    EXCLUDED_SCORE
                } else {
                    valid += 1;
                    squared(c.point, self.from)
                }
            })
            .collect();
        if valid == 0 {
            return Vec::new();
        }
        let mut order: Vec<_> = (0..candidates.len()).collect();
        quick_sort(&mut order, &scores);
        if valid > 1
            && !self.ignore_lot
            && self.flags & 7 != 2
            && squared(self.from, self.to) >= 0.01
        {
            if let Some(forward) = unit(sub(self.to, self.from)) {
                let leading = &mut order[..valid.min(6)];
                for &index in leading.iter() {
                    let c = &candidates[index];
                    let other = squared(c.point, self.to);
                    if scores[index] > 0.01 && other > 0.01 && !matches!(c.kind, 7 | 13) {
                        let v = sub(c.point, [self.from[0], self.to[1]]);
                        let inv = distance(v, [0.; 2]).recip();
                        let direction = [v[0] * inv as f32, (f64::from(v[1]) * inv) as f32];
                        scores[index] += (1. - dot(direction, forward)) * other;
                    }
                }
                quick_sort(leading, &scores);
            }
        }
        if let Some(stop) = order.iter().position(|&i| scores[i] >= EXCLUDED_SCORE) {
            order.truncate(stop);
        }
        order
    }
}

impl StreetGraph<'_> {
    pub(super) fn blocked(&self, index: usize) -> bool {
        self.changes
            .get(&index)
            .copied()
            .unwrap_or_else(|| self.graph.nodes[index].usage & 0x80 != 0)
    }

    fn tile(&self, point: Point) -> Option<u16> {
        let [x, z] =
            [0, 1].map(|i| ((f64::from(point[i]) - f64::from(self.extents[i])) / 32.) as i64);
        let [w, h] = self.graph.dimensions.map(i64::from);
        if point[0] < 0.
            || point[1] < 0.
            || point[0] >= self.extents[2]
            || point[1] >= self.extents[3]
            || !(0..w).contains(&x)
            || !(0..h).contains(&z)
        {
            return None;
        }
        u16::try_from(z * w + x).ok()
    }

    fn tiles(&self, from: Point, pass: i32) -> impl Iterator<Item = u16> + '_ {
        let [cols, rows] = from.map(|v| {
            let local = ((v as i32) % 32) as u32;
            let lo = if local < 10 { -1 } else { 0 };
            let hi = if local >= 21 { 1 } else { 0 };
            lo - pass..=hi + pass
        });
        cols.flat_map(move |dx| {
            rows.clone()
                .filter_map(move |dz| self.tile(add(from, [dx as f32 * 32., dz as f32 * 32.])))
        })
    }

    fn position(&self, index: usize) -> Point {
        let [x, z, _, _] = self.extents;
        add([x, z], waypoint_xz(&self.graph.nodes[index]))
    }

    pub(super) fn lot_centre(&self, centre: Point) -> Result<Option<Waypoint>, Unsupported> {
        let Some(tile) = self.tile(centre) else {
            return Ok(None);
        };
        for (local, index) in self.components.tile(tile)?.enumerate() {
            if squared(centre, self.position(index)) < 1. {
                return Ok(Some([tile, local as u16]));
            }
        }
        Ok(None)
    }

    fn gather(
        &self,
        query: Query,
        pass: i32,
        portal: &mut impl FnMut(Point, Waypoint) -> Result<Option<Point>, Unsupported>,
        on_axis: &mut impl FnMut(Point) -> Result<bool, Unsupported>,
    ) -> Result<Vec<Candidate>, Unsupported> {
        let mut candidates = Vec::new();
        for tile in self.tiles(query.from, pass) {
            for (local, index) in self.components.tile(tile)?.enumerate() {
                let node = &self.graph.nodes[index];
                let kind = node.usage & 0x1F;
                if self.blocked(index) || !query.admits(kind) {
                    continue;
                }
                let mut point = self.position(index);
                if query.flags & 0x800 != 0 && !on_axis(point)? {
                    continue;
                }
                if !node.edges.iter().any(|e| !self.blocked(e.target)) {
                    continue;
                }
                let key = [tile, local as u16];
                if matches!(kind, 2 | 21) {
                    // The boundary waypoint's quantized point is not the exit.
                    let centre = node.edges[0].target;
                    if self.graph.nodes[centre].usage & 0x1F != 1 {
                        continue;
                    }
                    let Some(exit) = portal(self.position(centre), key)? else {
                        continue;
                    };
                    point = exit;
                }
                candidates.push(Candidate { key, point, kind });
            }
        }
        Ok(candidates)
    }

    pub(super) fn find(
        &self,
        query: Query,
        limit: usize,
        mut portal: impl FnMut(Point, Waypoint) -> Result<Option<Point>, Unsupported>,
        mut on_axis: impl FnMut(Point) -> Result<bool, Unsupported>,
        mut visible: impl FnMut(Point) -> Result<bool, Unsupported>,
    ) -> Result<Vec<Waypoint>, Unsupported> {
        let mut keys = Vec::new();
        if limit == 0 || query.flags & 7 == 0 {
            return Ok(keys);
        }
        for pass in 0..3 {
            let candidates = self.gather(query, pass, &mut portal, &mut on_axis)?;
            for index in query.ranked(&candidates) {
                let c = &candidates[index];
                if visible(c.point)? {
                    keys.push(c.key);
                    if keys.len() == limit {
                        break;
                    }
                }
            }
            if !keys.is_empty() {
                break;
            }
        }
        Ok(keys)
    }
}

#[cfg(test)]
mod tests {
    use oh_formats::world_routing::{Edge, Node};

    use super::*;

    fn vertex(tile: [u32; 2], kind: u16, point: [u8; 2], edges: &[usize]) -> Node {
        Node {
            tile,
            point,
            usage: kind,
            edges: edges
                .iter()
                .map(|&target| Edge { target, kind: 1 })
                .collect(),
        }
    }

    fn graph(nodes: Vec<Node>) -> Graph {
        Graph {
            dimensions: [5, 5],
            nodes,
        }
    }

    fn street<'a>(graph: &'a Graph, components: &'a Components) -> StreetGraph<'a> {
        static PERSISTED: UpdatedExits = UpdatedExits::new();
        StreetGraph {
            graph,
            components,
            extents: [0., 0., 160., 160.],
            changes: &PERSISTED,
        }
    }

    fn search(from: Point, to: Point) -> Query {
        Query {
            from,
            to,
            flags: 1,
            ignore_lot: false,
        }
    }

    #[test]
    fn tile_window_expands_towards_the_nearest_edges_first() {
        let graph = graph(vec![]);
        let components = Components::new(&graph);
        let street = street(&graph, &components);
        let tiles = |point, pass| street.tiles(point, pass).collect::<Vec<_>>();
        assert_eq!(tiles([73.99, 85.], 0), [11, 16, 12, 17]);
        assert_eq!(tiles([74., 84.99], 0), [12]);
        assert_eq!(tiles([74., 84.99], 1), [6, 11, 16, 7, 12, 17, 8, 13, 18]);
        assert_eq!(tiles([1., 1.], 0), [0]);
        assert_eq!(tiles([159., 159.], 0), [24]);
        assert_eq!(tiles([74., 84.99], 2).len(), 25);
    }

    #[test]
    fn lot_centre_picks_first_within_a_metre_and_never_the_adjacent_tile() {
        let graph = graph(vec![
            vertex([0, 0], 1, [255, 0], &[]),
            vertex([1, 0], 1, [8, 0], &[]),
            vertex([1, 0], 2, [7, 0], &[]),
            vertex([1, 0], 1, [0, 0], &[]),
        ]);
        let components = Components::new(&graph);
        let street = street(&graph, &components);
        assert_eq!(street.lot_centre([32., 0.]), Ok(Some([1, 1])));
        assert_eq!(street.lot_centre([32., 4.]), Ok(None));
        assert_eq!(street.lot_centre([-1., 4.]), Ok(None));
    }

    #[test]
    fn filters_use_both_usage_and_the_targets_of_outgoing_edges() {
        let graph = graph(vec![
            vertex([0; 2], 0x80 | 1, [0; 2], &[1]),
            vertex([0; 2], 8, [2; 2], &[0, 3]),
            vertex([0; 2], 13, [4; 2], &[0]),
            vertex([0; 2], 13, [6; 2], &[1]),
            vertex([0; 2], 19, [8; 2], &[3]),
            vertex([0; 2], 17, [10; 2], &[4]),
            vertex([0; 2], 7, [12; 2], &[]),
        ]);
        let components = Components::new(&graph);
        let street = street(&graph, &components);
        let find = |flags| {
            street.find(
                Query {
                    flags,
                    ..search([0.; 2], [0.; 2])
                },
                10,
                |_, _| Err(Unsupported),
                |[x, _]| Ok(x >= 0.5),
                |_| Ok(true),
            )
        };
        assert_eq!(find(2), Ok(vec![[0, 1], [0, 3]]));
        assert_eq!(find(0x802), Ok(vec![[0, 3]]));
        assert_eq!(find(1), Ok(vec![[0, 3], [0, 4]]));
        assert_eq!(find(0x4001), Ok(vec![[0, 4]]));
    }

    #[test]
    fn boundary_positions_are_read_from_the_lot_of_the_first_neighbour() {
        let graph = graph(vec![
            vertex([0; 2], 1, [50; 2], &[1]),
            vertex([0; 2], 21, [60; 2], &[0]),
            vertex([0; 2], 2, [2; 2], &[1]),
            vertex([0; 2], 7, [20; 2], &[1]),
        ]);
        let components = Components::new(&graph);
        let street = street(&graph, &components);
        let portal = |centre, key| {
            assert_eq!(centre, [6.25, 6.25]);
            assert_eq!(key, [0, 1]);
            Ok(Some([0.5, 0.5]))
        };
        let mut query = search([0.; 2], [0.; 2]);
        let keys = street.find(query, 2, portal, |_| Err(Unsupported), |_| Ok(true));
        assert_eq!(keys, Ok(vec![[0, 1], [0, 3]]));
        query.ignore_lot = true;
        let keys = street.find(query, 4, portal, |_| Err(Unsupported), |_| Ok(true));
        assert_eq!(keys, Ok(vec![[0, 3]]));
    }

    #[test]
    fn refreshed_exits_replace_saved_access_for_vertices_and_incoming_links() {
        use super::super::super::{
            connectivity::{Area, LotConnectivity},
            portal_cost::PortalObject,
        };
        use std::sync::Arc;
        let graph = graph(vec![
            vertex([0; 2], 1, [50; 2], &[1]),
            vertex([0; 2], 0x82, [8; 2], &[0]),
            vertex([0; 2], 7, [9; 2], &[1]),
            vertex([0; 2], 21, [10; 2], &[0]),
            vertex([0; 2], 7, [11; 2], &[3]),
        ]);
        let components = Components::new(&graph);
        let mut map = LotConnectivity {
            areas: vec![Area::default(); 5],
            // The graph has no vertex 9.
            edge_waypoints: [(1, 0), (3, 1), (9, 2)].into(),
            ..Default::default()
        };
        map.areas[4].portals = [1u32 << 14, (3 << 14) | (1 << 29), 9 << 14]
            .map(|waypoint| {
                Some(Arc::new(PortalObject {
                    flags: 2,
                    waypoint,
                    ..Default::default()
                }))
            })
            .to_vec();
        let find = |map: &LotConnectivity| {
            let changes = exit_changes([map], &components).unwrap();
            let street = StreetGraph {
                changes: &changes,
                ..street(&graph, &components)
            };
            street
                .find(
                    search([0.; 2], [0.; 2]),
                    5,
                    |_, key| Ok(Some([key[1] as f32; 2])),
                    |_| Err(Unsupported),
                    |_| Ok(true),
                )
                .unwrap()
        };
        assert_eq!(find(&map), vec![[0, 4], [0, 3]]);
        map.exits_refreshed = true;
        assert_eq!(find(&map), vec![[0, 1], [0, 2], [0, 0]]);
        assert_ne!(graph.nodes[1].usage & 0x80, 0);
    }

    #[test]
    fn direction_reorders_only_the_first_six_and_roads_keep_their_distance() {
        let graph = graph(
            (0..8)
                .map(|i| {
                    let x = if i == 7 { 160 } else { 80 - i * 8 };
                    vertex([0; 2], if i == 4 || i == 6 { 13 } else { 3 }, [x, 80], &[0])
                })
                .collect(),
        );
        let components = Components::new(&graph);
        let street = street(&graph, &components);
        let keys = street
            .find(
                search([10.; 2], [20., 10.]),
                8,
                |_, _| Err(Unsupported),
                |_| Err(Unsupported),
                |_| Ok(true),
            )
            .unwrap();
        assert_eq!(&keys[..2], &[[0, 0], [0, 4]]);
        assert_eq!(&keys[6..], &[[0, 6], [0, 7]]);
    }

    #[test]
    fn an_empty_visibility_pass_widens_the_search_and_a_hit_stops_it() {
        let graph = graph(vec![
            vertex([0, 0], 13, [120, 120], &[1]),
            vertex([1, 0], 13, [0, 120], &[2]),
            vertex([2, 0], 13, [0, 120], &[0]),
        ]);
        let components = Components::new(&graph);
        let street = street(&graph, &components);
        let mut probes = Vec::new();
        let result = street.find(
            search([15.; 2], [100., 15.]),
            8,
            |_, _| Err(Unsupported),
            |_| Err(Unsupported),
            |p| {
                probes.push(p);
                Ok(p[0] > 30.)
            },
        );
        assert_eq!(result, Ok(vec![[1, 0]]));
        assert_eq!(probes, [[15., 15.], [15., 15.], [32., 15.]]);
    }
}
