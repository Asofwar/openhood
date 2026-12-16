//! Water-level, model-corner and shoreline tests for object placement.

use super::{mounted::rotation, Unsupported};
use crate::{
    route_search::{planner::lot_entry::waypoint_xz, radial::RadialWorld, world::SavedSearchWorld},
    saved_native_reader::{offscreen_road::slope, Reader},
};
use oh_world::native_objects::rotate_vector;

pub(super) const POND: u32 = 0x40_0000;
pub(super) const OCEAN: u32 = 0x80_0000;
pub(super) const CUSTOM: u32 = 0x100_0000;

/// Require a single pond under the model, excluding bridge decks.
pub(super) fn on_pond(
    world: &SavedSearchWorld<'_>,
    [sx, _, sz]: [f32; 3],
    [x, z]: [f32; 2],
    bounds: Option<slope::Bounds>,
    facing: u32,
) -> Result<bool, Unsupported> {
    let pond = |x, z| world.pond_at(x, z, true).map(|found| found.map(|p| p.0));
    let Some(id) = pond(x, z)? else {
        return Ok(false);
    };
    if pond(sx, sz)?.is_some_and(|initial| initial != id) {
        return Ok(false);
    }
    for [u, v] in slope::corners([x, z], bounds, rotation(facing)) {
        if pond(u, v)? != Some(id) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Center and corners share the same water plane, even at the shore.
pub(super) struct Depth {
    position: [f32; 2],
    bounds: slope::Bounds,
    range: [f32; 2],
    pub(super) water: f32,
}

impl Depth {
    pub(super) fn probe(
        world: &SavedSearchWorld<'_>,
        position @ [x, z]: [f32; 2],
        on_lot: bool,
        bounds: Option<slope::Bounds>,
        range: [f32; 2],
    ) -> Result<Option<Self>, Unsupported> {
        let Some(bounds) = bounds else {
            return Ok(None);
        };
        let ground = world.ground_sample(position, 0, on_lot, false, false)?;
        let water = world
            .water_level_at(x, z, false)?
            .unwrap_or_else(|| world.water_height());
        let [min, max] = range;
        Ok((min..max).contains(&(water - ground)).then_some(Self {
            position,
            bounds,
            range,
            water,
        }))
    }

    pub(super) fn fits(
        &self,
        world: &SavedSearchWorld<'_>,
        facing: u32,
    ) -> Result<bool, Unsupported> {
        let [min, max] = self.range;
        for point in slope::corners(self.position, Some(self.bounds), rotation(facing)) {
            let floor = world.ground_sample(point, 0, true, false, false)?;
            if !(min..=max).contains(&(self.water - floor)) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// A zero mask tests the unrotated rectangle but retains the chosen heading.
pub(super) fn orientation(
    base: u32,
    mask: u32,
    mut fits: impl FnMut(u32) -> Result<bool, Unsupported>,
) -> Result<Option<u32>, Unsupported> {
    if mask == 0 {
        return Ok(fits(0)?.then_some(base));
    }
    for offset in 1..8 {
        let slot = (base + offset) & 7;
        if fits(slot)? {
            return Ok(Some(slot));
        }
    }
    Ok(None)
}

/// The nearest point and a second point define the shore tangent.
#[derive(Default)]
struct Shore {
    nearest: Option<(f32, [f32; 2])>,
    second: Option<(f32, [f32; 2])>,
}

impl Shore {
    fn visit(&mut self, [x, z]: [f32; 2], p @ [u, v]: [f32; 2]) {
        let distance = (x - u) * (x - u) + (z - v) * (z - v);
        match self.nearest {
            Some((first, _)) if distance == first => {}
            Some((first, _)) if distance > first => {
                if self.second.map_or(true, |(d, _)| distance < d) {
                    self.second = Some((distance, p));
                }
            }
            _ => {
                // Finding a new minimum moves the old position into the
                // second slot without tightening its distance threshold.
                if let (Some((_, previous)), Some((_, second))) =
                    (self.nearest.replace((distance, p)), self.second.as_mut())
                {
                    *second = previous;
                }
            }
        }
    }

    fn normal(&self, [x, z]: [f32; 2]) -> Option<f32> {
        let (_, [a, b]) = self.nearest?;
        let [mut dx, mut dz] = match self.second {
            Some((_, [c, d])) => [b - d, c - a],
            None => [x - a, z - b],
        };
        if dx == 0. && dz == 0. {
            return None;
        }
        if self.second.is_some() && dx * (x - a) + dz * (z - b) > 0. {
            dx = -dx;
            dz = -dz;
        }
        Some(dx.atan2(dz))
    }
}

pub(super) fn ocean_angle(
    reader: &Reader,
    world: &SavedSearchWorld<'_>,
    position @ [x, _, z]: [f32; 3],
    bounds: Option<slope::Bounds>,
    on_lot: bool,
) -> Result<Option<f32>, Unsupported> {
    let routing = reader.routing.as_ref().ok_or(Unsupported)?;
    let grid = &routing.grid;
    let mut shore = Shore::default();
    for link in &grid.shores {
        let vertex = routing
            .components
            .dense([(link.key >> 16) as u16, link.key as u16])?;
        let node = routing.graph.nodes.get(vertex).ok_or(Unsupported)?;
        if node.usage & 31 != 21 {
            let [u, v] = waypoint_xz(node);
            shore.visit([x, z], [grid.origin[0] + u, grid.origin[1] + v]);
        }
    }
    if let Some(lot) = world.lot_containing(x, z)? {
        let links = grid.lot_shores.as_ref().ok_or(Unsupported)?;
        if let Some(cells) = links.get(&lot.id) {
            for &(land, _) in cells {
                shore.visit([x, z], grid.center(land));
            }
        }
    }
    let Some(mut angle) = shore.normal([x, z]) else {
        return Ok(None);
    };
    let (s, c) = (angle * 0.5).sin_cos();
    let direction = [0., s, 0., c];
    if !on_lot
        && !slope::flat(position, direction, bounds, slope::mounted_limit()?, |at| {
            world.ground_sample(at, 0, true, false, false)
        })?
    {
        return Ok(None);
    }
    let [dx, _, dz] = rotate_vector(direction, [0., 0., -4.]);
    if world.ground_sample([x + dx, z + dz], 0, true, true, false)? <= world.water_height() {
        angle += std::f32::consts::PI;
    }
    Ok(Some(angle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facings_skip_the_starting_slot_except_for_the_unrotated_test() {
        let mut trials = Vec::new();
        assert_eq!(
            orientation(6, 0x80, |slot| {
                trials.push(slot);
                Ok(slot == 1)
            }),
            Ok(Some(1))
        );
        assert_eq!(trials, [7, 0, 1]);
        assert_eq!(orientation(2, 0, |slot| Ok(slot == 0)), Ok(Some(2)));
        assert_eq!(orientation(6, 1, |slot| Ok(slot == 6)), Ok(None));
    }

    #[test]
    fn a_coastline_uses_distinct_distances_even_with_repeated_targets() {
        let at = [3., 1.];
        let mut shore = Shore::default();
        assert_eq!(shore.normal(at), None);
        for p in [[0., 4.], [0., 0.], [0., 0.], [0., 2.], [0., 3.]] {
            shore.visit(at, p);
        }
        assert_eq!(shore.second, Some((13., [0., 3.])));
        assert_eq!(shore.normal(at), Some(-std::f32::consts::FRAC_PI_2));
    }

    #[test]
    fn a_new_nearest_vertex_moves_only_the_second_position() {
        let mut shore = Shore::default();
        for point in [[3., 0.], [0., 5.], [2., 0.]] {
            shore.visit([0.; 2], point);
        }
        assert_eq!(shore.second, Some((25., [3., 0.])));
        shore.visit([0.; 2], [0., 4.]);
        assert_eq!(shore.second, Some((16., [0., 4.])));
    }
}
