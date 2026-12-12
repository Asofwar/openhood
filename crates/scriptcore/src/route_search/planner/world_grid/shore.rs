//! Shoreline associations between the land graph and the water grid.

use oh_formats::world_routing::Graph;

use super::{Shore, WorldGrid, NONE, SHORE};
use crate::route_plan::Unsupported;

const DIRECTIONS: [[i32; 2]; 8] = [
    [0, -1],
    [-1, 0],
    [1, 0],
    [0, 1],
    [-1, -1],
    [1, -1],
    [-1, 1],
    [1, 1],
];

pub(super) struct Coast<'a> {
    pub(super) sea: f32,
    pub(super) on_lot: &'a dyn Fn([f32; 2]) -> bool,
    pub(super) ground: &'a dyn Fn([f32; 2]) -> Result<f32, Unsupported>,
    pub(super) pond: &'a dyn Fn([f32; 2]) -> Result<bool, Unsupported>,
    pub(super) can_wade: &'a dyn Fn([f32; 2]) -> Result<bool, Unsupported>,
}

impl WorldGrid {
    /// Rebuild the shore flags in graph order. A vertex can have several
    /// targets, even for one region. Their direction order is significant.
    /// Return the usage changes separately so a failed probe cannot publish
    /// part of the graph while the world is being prepared.
    pub(super) fn connect(
        &mut self,
        graph: &Graph,
        coast: &Coast<'_>,
        waypoint: impl Fn(usize) -> Result<[u16; 2], Unsupported>,
    ) -> Result<Vec<(usize, u16)>, Unsupported> {
        self.shores.clear();
        let mut changes = Vec::new();
        for (index, node) in graph.nodes.iter().enumerate() {
            let (base, linked) = match node.usage & 31 {
                16 | 19 => (16, 19),
                2 | 21 => (2, 21),
                _ => continue,
            };
            let [tile, vertex] = waypoint(index)?;
            let key = (u32::from(tile) << 16) | u32::from(vertex);
            let point = [0, 1].map(|i| {
                (f64::from(self.origin[i])
                    + 32. * f64::from(node.tile[i])
                    + f64::from(node.point[i]) * 0.125) as f32
            });
            let near = base == 2 && self.contains(point);
            let start = self.shores.len();
            self.targets(coast, key, point, if near { 0.1 } else { 1.5 })?;
            let connected = self.shores.len() > start;
            if connected && base == 16 {
                let [x, z] = self.shore_coords(point, [0, 0]);
                let cell = z.wrapping_mul(self.width).wrapping_add(x);
                if let Some([region, flags]) = self.cells.get_mut(cell as usize) {
                    if *region == 0 && *flags & 1 == 0 {
                        *region = SHORE;
                    }
                }
            }
            let usage = (node.usage & !31) | if connected { linked } else { base };
            if usage != node.usage {
                changes.push((index, usage));
            }
        }
        Ok(changes)
    }

    fn shore_coords(&self, point: [f32; 2], direction: [i32; 2]) -> [u32; 2] {
        [0, 1].map(|i| {
            let offset = (f64::from(point[i]) - f64::from(self.origin[i])) * 0.25;
            (offset + f64::from(direction[i]) + f64::from(0.01_f32)) as i64 as u32
        })
    }

    fn targets(
        &mut self,
        coast: &Coast<'_>,
        key: u32,
        point: [f32; 2],
        step: f32,
    ) -> Result<(), Unsupported> {
        let ground = (coast.ground)(point)?;
        for dir in DIRECTIONS {
            let [x, z] = self.shore_coords(point, dir);
            if x >= self.width || z >= self.height {
                continue;
            }
            let cell = z * self.width + x;
            let region = self.region(cell);
            if matches!(region, 0 | SHORE) || (coast.on_lot)(self.center(cell)) {
                continue;
            }
            // Test submersion beside the vertex, but look up a full cell away.
            let probe =
                [0, 1].map(|i| (f64::from(point[i]) + f64::from(dir[i]) * f64::from(step)) as f32);
            let level = (coast.ground)(probe)?;
            if level >= coast.sea && !(coast.pond)(probe)? {
                continue;
            }
            let shallow = if f64::from(level) > f64::from(ground) - 1. && (coast.can_wade)(probe)? {
                cell
            } else {
                NONE
            };
            let stride = dir[1] * self.width as i32 + dir[0];
            let deep = (0..10)
                .map(|i| cell.wrapping_add_signed(i * stride))
                .take_while(|&i| self.region(i) == region && !(coast.on_lot)(self.center(i)))
                .find(|&i| self.flags(i) & 2 == 0)
                .unwrap_or(NONE);
            if shallow != NONE || deep != NONE {
                self.shores.push(Shore {
                    key,
                    region,
                    shallow,
                    deep,
                });
            }
        }
        Ok(())
    }
}
