//! Disembarkation is a placement search. A world waypoint and a submerged
//! lot vertex use different offsets and different retry rules.
use super::planner::{job::PlanParams, streets};
use super::{
    world::SavedSearchWorld,
    world_lot::{LotPoint, LotView},
    Unsupported,
};
use crate::road_network::RoadPlace;

type Point = [f32; 2];

fn outward([x, z]: Point, [u, v]: Point) -> Point {
    let [dx, _, dz, _] = super::radial::normalize([x - u, 0., z - v, x - u]);
    [dx, dz]
}

fn place([x, y, z]: [f32; 3], [dx, dz]: Point, offset: f32) -> Result<RoadPlace, Unsupported> {
    let rotation =
        super::planner::path::segments::orientation([-dx, 0., -dz, 0.]).ok_or(Unsupported)?;
    Ok(RoadPlace {
        position: [x + dx * offset, y, z + dz * offset],
        rotation,
    })
}

impl LotView {
    fn landing_edges(&self, sea: f32, at: Point) -> Result<Vec<[Point; 2]>, Unsupported> {
        const STEPS: [[i32; 2]; 8] = [
            [1, 0],
            [1, -1],
            [0, -1],
            [-1, -1],
            [-1, 0],
            [-1, 1],
            [0, 1],
            [1, 1],
        ];
        if self.water.as_ref().map_err(|_| Unsupported)?.is_none() {
            return Ok(Vec::new());
        }
        let height = |[x, z]: Point| self.floor(LotPoint { x, y: 0., z }, 0).map(|h| h as f32);
        let limit = sea - self.origin[1];
        let mut edges = Vec::new();
        for i in 0..self.width as i32 {
            for j in 0..self.depth as i32 {
                let land = [i as f32, j as f32];
                if height(land)? <= limit {
                    continue;
                }
                for [a, b] in STEPS {
                    let (u, v) = (i + a, j + b);
                    if !(0..=self.width as i32).contains(&u)
                        || !(0..=self.depth as i32).contains(&v)
                    {
                        continue;
                    }
                    let water = [u as f32, v as f32];
                    if height(water)? <= limit {
                        edges.push([land, water]);
                        break;
                    }
                }
            }
        }
        let d = |p: Point| {
            let [u, v] = [0, 1].map(|i| p[i] - at[i]);
            v * v + u * u
        };
        edges.sort_by(|a, b| d(a[0]).total_cmp(&d(b[0])));
        Ok(edges)
    }
}

impl SavedSearchWorld<'_> {
    pub(crate) fn disembark(
        &self,
        from @ [x, _, z]: [f32; 3],
        count: u32,
        mut clear: impl FnMut(RoadPlace) -> Result<bool, Unsupported>,
    ) -> Result<Vec<RoadPlace>, Unsupported> {
        let mut results = Vec::new();
        if count == 0 {
            return Ok(results);
        }
        if let Some(lot) = self.lot_containing(x, z)?.filter(|lot| lot.submerged) {
            let local = lot.local(from);
            for [land, water] in
                lot.landing_edges(self.sea_level.unwrap_or(-100.), [local.x, local.z])?
            {
                let p @ [a, b] = lot.world_xz(land);
                let dir = outward(p, lot.world_xz(water));
                let pose = place(
                    [a, self.ground_sample(p, 0, true, false, true)?, b],
                    dir,
                    0.25,
                )?;
                if clear(pose)? {
                    results.push(pose);
                    if results.len() == count as usize {
                        break;
                    }
                }
            }
            return Ok(results);
        }
        let routing = self.routing.ok_or(Unsupported)?;
        let keys = streets::world::waypoints(
            self,
            [x, z],
            [x, z],
            None,
            false,
            0x4107,
            &PlanParams::default(),
            true,
            count.wrapping_add(10) as usize,
        )?;
        for key @ [tile, index] in keys {
            let node = routing
                .graph
                .nodes
                .get(routing.components.dense(key)?)
                .ok_or(Unsupported)?;
            // This path uses the quantized graph coordinates directly.
            let p @ [a, b] =
                [0, 1].map(|j| node.tile[j] as f32 * 32. + f32::from(node.point[j]) * 0.125);
            let ground = self.ground_sample(p, 0, false, false, true)?;
            let cell = routing.grid.link(
                u32::from(tile) << 16 | u32::from(index),
                0,
                true,
                true,
                false,
            );
            let (dir, offset) = if cell == u32::MAX {
                ([1., 1.], 0.)
            } else {
                (outward(p, routing.grid.center(cell)), 0.05)
            };
            let mut pose = place([a, ground, b], dir, offset)?;
            if !clear(pose)? {
                pose.position[0] += 0.2 * dir[0];
                pose.position[2] += 0.2 * dir[1];
                if !clear(pose)? {
                    continue;
                }
            }
            results.push(pose);
            if results.len() == count as usize {
                break;
            }
        }
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steps_away_from_water_but_faces_back_towards_it() {
        let direction = outward([3., 6.], [3., 8.]);
        let pose = place([3., 0.4, 6.], direction, 0.25).unwrap();
        assert_eq!(pose.position, [3., 0.4, 5.75]);
        assert!((pose.rotation[3].abs() - 1.).abs() < 1e-6);
    }
}
