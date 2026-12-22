//! World A* on ordered graph edges and bidirectional shoreline references.

use super::super::{
    local::Heap,
    lot_entry::waypoint_xz,
    world_grid::{Shore, WorldGrid},
};
use super::{
    links::{kind, squared, vertex, Answers, Travel, UNREACHABLE},
    PathWorld, Unsupported, Waypoint,
};

type Xz = [f32; 2];

pub(super) struct Walk {
    pub(super) path: Vec<Waypoint>,
    pub(super) nearest: Waypoint,
}

#[derive(Clone, Copy)]
struct Visit {
    key: Waypoint,
    cost: f32,
    parent: Option<u32>,
}

fn trace(visits: &[Visit], mut node: Visit) -> Vec<Waypoint> {
    let mut path = vec![node.key];
    while let Some(i) = node.parent {
        node = visits[i as usize];
        path.push(node.key);
    }
    path.reverse();
    path
}

fn available(grid: &WorldGrid, shore: &Shore, deep: bool, usage: u16) -> bool {
    let cell = if deep { shore.deep } else { shore.shallow };
    cell != u32::MAX && (usage == 21 || !grid.blocked.contains(&cell))
}

fn index(world: &impl PathWorld, key: Waypoint) -> Result<usize, Unsupported> {
    if key[0] == u16::MAX {
        let region = u8::try_from(key[1]).map_err(|_| Unsupported)?;
        Ok(world.graph()?.nodes.len() + usize::from(region))
    } else {
        world.components()?.dense(key)
    }
}

impl Travel {
    /// A small disk is a first attempt only. A failed search starts fresh.
    pub(super) fn search(&mut self, world: &impl PathWorld) -> Result<Walk, Unsupported> {
        self.answers = Answers::for_search(world.graph()?.nodes.len());
        let walk = self.search_twice(world);
        self.answers = Answers::default();
        walk
    }

    fn search_twice(&mut self, world: &impl PathWorld) -> Result<Walk, Unsupported> {
        self.circle = self.limit(world)?;
        let first = self.walk(world)?;
        if !first.path.is_empty() || self.circle.is_none() {
            return Ok(first);
        }
        self.circle = None;
        self.walk(world)
    }

    fn limit(&self, world: &impl PathWorld) -> Result<Option<(Xz, f32)>, Unsupported> {
        let point = |side: usize| {
            let key = self.anchors[side];
            if self.flags & (1 << side) != 0 || key[0] == u16::MAX {
                Ok(self.ends[side].point)
            } else {
                vertex(world, key).map(waypoint_xz)
            }
        };
        let a = point(0)?;
        let b = point(1)?;
        let radius = squared(a, b).sqrt() * 0.5 + 48.;
        let centre = std::array::from_fn(|i| (a[i] + b[i]) * 0.5);
        Ok((radius < 600.).then_some((centre, radius * radius)))
    }

    fn neighbors(
        &self,
        world: &impl PathWorld,
        key: Waypoint,
        mut visit: impl FnMut(Waypoint, u8) -> Result<(), Unsupported>,
    ) -> Result<(), Unsupported> {
        if key[0] == u16::MAX {
            let grid = world.grid()?.ok_or(Unsupported)?.cells;
            let region = u8::try_from(key[1]).map_err(|_| Unsupported)?;
            for shore in grid.region_shores(region) {
                let dest = [(shore.key >> 16) as u16, shore.key as u16];
                let usage = kind(vertex(world, dest)?);
                if self.flags & 0x200 != 0 && usage != 21 {
                    continue;
                }
                if available(grid, shore, self.deep(), usage) {
                    visit(dest, 8)?;
                }
            }
            return Ok(());
        }
        let node = vertex(world, key)?;
        let graph = world.graph()?;
        let components = world.components()?;
        for edge in &node.edges {
            let next = components.key(graph, edge.target)?;
            visit(next, if node.usage & 0x40 != 0 { edge.kind } else { 0 })?;
        }
        let usage = kind(node);
        if matches!(usage, 19 | 21) && self.flags & 0x80 != 0 {
            let grid = world.grid()?.ok_or(Unsupported)?.cells;
            let packed = (u32::from(key[0]) << 16) | u32::from(key[1]);
            for shore in grid.shores(packed) {
                if available(grid, shore, self.flags & 0x100 != 0, usage) {
                    visit([u16::MAX, u16::from(shore.region)], 8)?;
                }
            }
        }
        Ok(())
    }

    fn walk(&mut self, world: &impl PathWorld) -> Result<Walk, Unsupported> {
        let [start, goal] = self.anchors;
        let mut best = self.configure(world)?;
        let mut nearest = start;
        let mut visits = vec![Visit {
            key: start,
            cost: 0.,
            parent: None,
        }];
        let mut open = Heap::default();
        let mut closed = vec![false; world.graph()?.nodes.len() + 256];
        let mut estimates = vec![None; closed.len()];
        open.push((0, best));
        while let Some(current) = open.next() {
            let node = visits[current as usize];
            let mark = &mut closed[index(world, node.key)?];
            if *mark {
                continue;
            }
            if node.key == goal {
                return Ok(Walk {
                    path: trace(&visits, node),
                    nearest,
                });
            }
            *mark = true;
            let parent = node.parent.map(|i| visits[i as usize].key);
            self.neighbors(world, node.key, |next, kind| {
                let at = index(world, next)?;
                if closed[at] {
                    return Ok(());
                }
                let step = self.step(world, node.key, next, kind, parent)?;
                if step.is_nan() || step >= UNREACHABLE {
                    return Ok(());
                }
                let estimate = match estimates[at] {
                    Some(estimate) => estimate,
                    None => *estimates[at].insert(self.estimate(world, next)?),
                };
                let cost = node.cost + step;
                let number = u32::try_from(visits.len()).map_err(|_| Unsupported)?;
                visits.push(Visit {
                    key: next,
                    cost,
                    parent: Some(current),
                });
                open.push((number, cost + estimate));
                if estimate < best {
                    best = estimate;
                    nearest = next;
                }
                Ok(())
            })?;
        }
        Ok(Walk {
            path: Vec::new(),
            nearest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::world_grid::{Shore, WorldGrid};
    use super::super::test_world::{network, World};
    use super::*;

    const A: Waypoint = [0, 0];
    const B: Waypoint = [0, 1];
    const C: Waypoint = [0, 2];
    const D: Waypoint = [0, 3];
    const WATER: Waypoint = [u16::MAX, 1];

    fn query(from: Waypoint, to: Waypoint) -> Travel {
        Travel {
            mode: 4,
            anchors: [from, to],
            ..Default::default()
        }
    }

    #[test]
    fn the_first_equal_estimate_wins_and_untagged_edges_are_invisible() {
        let mut world = network(&[
            ([0, 0], 0x44, &[(2, 6), (1, 6)]),
            ([8, 0], 0x44, &[(3, 6)]),
            ([8, 0], 0x44, &[(3, 6)]),
            ([16, 0], 4, &[]),
        ]);
        let mut trip = query(A, D);
        assert_eq!(trip.search(&world).unwrap().path, [A, C, D]);
        world.graph.as_mut().unwrap().nodes[0].usage = 4;
        let missing = trip.search(&world).unwrap();
        assert!(missing.path.is_empty());
        assert_eq!(missing.nearest, A);
        assert_eq!(query(A, A).search(&world).unwrap().path, [A]);
    }

    #[test]
    fn an_unreachable_goal_preserves_the_first_strictly_closer_vertex() {
        let world = network(&[
            ([0, 0], 0x44, &[(2, 6), (1, 6)]),
            ([8, 0], 4, &[]),
            ([8, 0], 4, &[]),
            ([16, 0], 4, &[]),
        ]);
        let result = query(A, D).search(&world).unwrap();
        assert!(result.path.is_empty());
        assert_eq!(result.nearest, C);
    }

    #[test]
    fn a_detour_may_leave_the_first_circle_only_on_the_second_pass() {
        let mut world = network(&[
            ([0, 0], 0x44, &[(2, 7)]),
            ([8, 0], 4, &[]),
            ([8, 0], 0x44, &[(1, 7)]),
        ]);
        let graph = world.graph.as_mut().unwrap();
        graph.dimensions = [3, 1];
        graph.nodes[2].tile = [2, 0];
        world.components = Some(super::super::Components::new(graph));
        let mut trip = query(A, B);
        assert_eq!(trip.search(&world).unwrap().path, [A, [2, 0], B]);
        assert_eq!(world.segments.borrow().len(), 2);
        assert!(trip.circle.is_none());
        trip.flags = 3;
        trip.ends[0].point = [0., 0.];
        trip.ends[1].point = [1104., 0.];
        assert_eq!(trip.limit(&world).unwrap(), None);
    }

    #[test]
    fn answers_about_a_waypoint_last_for_one_search() {
        let mut world = network(&[
            ([0, 0], 0x42, &[(1, 2), (2, 2)]),
            ([8, 0], 0x42, &[(3, 2)]),
            ([8, 8], 0x42, &[(3, 2)]),
            ([16, 0], 0x42, &[]),
        ]);
        let mut trip = query(A, D);
        // Another lot costs more, so the way leads through the same one.
        world.roots = [(A, 1), (B, 2), (C, 1), (D, 1)].into();
        assert_eq!(trip.search(&world).unwrap().path, [A, C, D]);
        let mut asked = world.asked.take();
        let number = asked.len();
        asked.sort_unstable();
        asked.dedup();
        assert_eq!(number, asked.len(), "a waypoint was asked for twice");
        world.roots = [(A, 1), (B, 1), (C, 2), (D, 1)].into();
        assert_eq!(trip.search(&world).unwrap().path, [A, B, D]);
        // Graph points count in eighths of a metre.
        world.forbidden = vec![[1., 0.]];
        assert_eq!(trip.search(&world).unwrap().path, [A, C, D]);
    }

    fn shores() -> World {
        let mut world = network(&[([0, 0], 19, &[]), ([16, 0], 19, &[])]);
        world.grid = Some(WorldGrid {
            shores: vec![
                Shore {
                    key: 0,
                    region: 1,
                    shallow: 0,
                    deep: u32::MAX,
                },
                Shore {
                    key: 1,
                    region: 1,
                    shallow: 1,
                    deep: 2,
                },
            ],
            cells: vec![[1, 0]; 3],
            sizes: vec![0, 3],
            ..Default::default()
        });
        world
    }

    #[test]
    fn a_water_connection_is_directional_and_respects_blocked_shores() {
        let mut world = shores();
        let mut trip = query(A, B);
        trip.flags = 0x80;
        assert_eq!(trip.search(&world).unwrap().path, [A, WATER, B]);
        trip.flags = 0x180;
        assert!(trip.search(&world).unwrap().path.is_empty());
        trip.anchors = [B, A];
        assert_eq!(trip.search(&world).unwrap().path, [B, WATER, A]);
        trip.params.path_type = 0xe00;
        assert!(trip.search(&world).unwrap().path.is_empty());
        trip.flags = 0x80;
        world.grid.as_mut().unwrap().blocked.insert(0);
        assert!(trip.search(&world).unwrap().path.is_empty());
        world.graph.as_mut().unwrap().nodes[0].usage = 21;
        trip.flags |= 0x200;
        assert_eq!(trip.search(&world).unwrap().path, [B, WATER, A]);
        trip.anchors = [A, B];
        assert!(trip.search(&world).unwrap().path.is_empty());
    }

    #[test]
    fn a_missing_world_query_is_not_a_closed_edge() {
        let world = World {
            blocked: None,
            ..network(&[([0, 0], 0x44, &[(1, 7)]), ([8, 0], 4, &[])])
        };
        assert!(query(A, B).search(&world).is_err());
    }
}
