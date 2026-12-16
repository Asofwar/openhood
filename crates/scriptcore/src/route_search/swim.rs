//! The high water mark is a search margin. Reducing a single island's
//! distance does not shrink that margin or change another island's radius.
use super::{world::SavedSearchWorld, Unsupported};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Discovery {
    distances: BTreeMap<u64, f32>,
    margin: f32,
}

impl Discovery {
    #[cfg(native_stubs)]
    pub(crate) fn forget_lot(&mut self, id: u64) {
        self.distances.remove(&id);
    }

    pub(crate) fn set(&mut self, lot: u64, radius: f32) {
        self.distances.insert(lot, radius);
        if self.margin < radius {
            self.margin = radius
        }
    }

    fn excludes(&self, world: &SavedSearchWorld<'_>, [x, z]: [f32; 2]) -> bool {
        let mut nearest = None;
        for (&id, &radius) in &self.distances {
            if radius == 0. {
                continue;
            }
            let Some(lot) = world.lot(id) else { continue };
            let local = lot.local([x, 0., z]);
            let [w, d] = lot.dimensions();
            if !(-self.margin < local.x
                && local.x < w + self.margin
                && -self.margin < local.z
                && local.z < d + self.margin)
            {
                continue;
            }
            // The island selector broadcasts the second world coordinate into both lanes.
            let rank = squared([z, z], [local.x, local.z]);
            if nearest.as_ref().map_or(true, |(score, _, _)| rank < *score) {
                nearest = Some((rank, lot.world_xz([w * 0.5, d * 0.5]), radius));
            }
        }
        nearest.is_some_and(|(_, center, radius)| {
            radius > 0. && squared([x, z], center).sqrt() < radius
        })
    }
}

fn squared([x, z]: [f32; 2], [a, b]: [f32; 2]) -> f32 {
    (z - b) * (z - b) + (x - a) * (x - a)
}

impl SavedSearchWorld<'_> {
    pub(crate) fn nearest_swim(
        &self,
        [x, _, z]: [f32; 3],
        islands: &Discovery,
    ) -> Result<Option<[[f32; 3]; 2]>, Unsupported> {
        let routing = self.routing.ok_or(Unsupported)?;
        let grid = &routing.grid;
        let mut best = f32::MAX;
        let mut winner = None;
        for shore in &grid.shores {
            if shore.shallow == u32::MAX {
                continue;
            }
            let index = routing
                .components
                .dense([(shore.key >> 16) as u16, shore.key as u16])?;
            let node = routing.graph.nodes.get(index).ok_or(Unsupported)?;
            if node.usage & 31 == 21 {
                continue;
            }
            let at = [0, 1].map(|i| {
                (f64::from(grid.origin[i])
                    + 32. * f64::from(node.tile[i])
                    + 0.125 * f64::from(node.point[i])) as f32
            });
            let distance = squared([x, z], at);
            if distance < best && !islands.excludes(self, at) {
                best = distance;
                winner = Some((at, shore.shallow));
            }
        }
        for (id, links) in grid.lot_shores.as_ref().ok_or(Unsupported)? {
            if islands.distances.get(id).is_some_and(|&radius| radius > 0.) {
                continue;
            }
            for &(land, water) in links {
                let at = grid.center(land);
                let distance = squared([x, z], at);
                if distance < best {
                    best = distance;
                    winner = Some((at, water));
                }
            }
        }
        let Some(([u, v], cell)) = winner else {
            return Ok(None);
        };
        let [a, b] = grid.center(cell);
        Ok(Some([
            [u, self.ground_sample([u, v], 0, true, false, true)?, v],
            [a, self.surface_height_at(a, b, 0, false, false)?, b],
        ]))
    }
}

/// The random phase is shared by all concentric rings.
fn rings(
    [x, z]: [f32; 2],
    mut radius: f32,
    phase: f32,
    mut probe: impl FnMut([f32; 2]) -> Result<Option<f32>, Unsupported>,
) -> Result<Option<[f32; 3]>, Unsupported> {
    use std::f32::consts::{FRAC_PI_6, TAU};
    while radius > 0. {
        let mut step = 0_f32;
        while step < TAU {
            let (s, c) = (f64::from(phase) + f64::from(step)).sin_cos();
            let u = x + (c * f64::from(radius)) as f32;
            let v = z + (s * f64::from(radius)) as f32;
            if let Some(y) = probe([u, v])? {
                return Ok(Some([u, y, v]));
            }
            step += FRAC_PI_6;
        }
        let next = radius - 2.;
        if next == radius {
            return Err(Unsupported);
        }
        radius = next;
    }
    Ok(None)
}

impl SavedSearchWorld<'_> {
    pub(crate) fn nearby_swim(
        &self,
        start: [f32; 2],
        distance: f32,
        minimum: f32,
    ) -> Result<Option<[f32; 3]>, Unsupported> {
        let grid = &self.routing.ok_or(Unsupported)?.grid;
        let region = grid.region(grid.cell(start));
        if !(1..127).contains(&region) {
            return Ok(None);
        }
        let draw = crate::random::clock_seed().wrapping_mul(0x278d_de6d) as i32;
        let fraction = f64::from(draw) / 4294967296. + 0.5;
        rings(
            start,
            distance,
            (fraction * f64::from(std::f32::consts::TAU)) as f32,
            |p @ [x, z]| {
                if grid.region(grid.cell(p)) != region {
                    return Ok(None);
                }
                let ground = self.ground_sample(p, 0, false, false, true)?;
                let water = self.surface_height_at(x, z, 0, false, true)?;
                Ok((f64::from(minimum) <= f64::from(water) - f64::from(ground)).then_some(water))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_ring_reuses_the_first_direction() {
        let mut points = Vec::new();
        let found = rings([2., 4.], 3., 0., |p| {
            points.push(p);
            Ok((p == [3., 4.]).then_some(7.))
        })
        .unwrap();
        assert_eq!(points.first(), Some(&[5., 4.]));
        assert_eq!(found, Some([3., 7., 4.]));
    }

    #[test]
    fn revealing_one_lot_keeps_the_original_search_margin() {
        let mut state = Discovery::default();
        state.set(18, 45.);
        state.set(24, 12.);
        state.set(18, 0.);
        assert_eq!(state.margin, 45.);
        assert_eq!(state.distances[&18], 0.);
        assert_eq!(state.distances[&24], 12.);
    }
}
