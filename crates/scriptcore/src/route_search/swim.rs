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

#[cfg(test)]
mod tests {
    use super::*;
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
