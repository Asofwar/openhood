//! Near-shore tests follow a segment from a Sim towards a selected
//! water point, preserving the identity of the target body of water.
use super::{
    world::SavedSearchWorld,
    world_lot::{LotPoint, LotView},
    Unsupported,
};

mod places;

#[derive(Clone, Copy)]
enum Water<'a> {
    Ocean(f32),
    Pond(usize),
    Lot(&'a LotView),
    Pool(&'a LotView, i32),
}

fn flooded(lot: &LotView, p: LotPoint) -> Result<bool, Unsupported> {
    if lot.layer(0).is_none() {
        return Ok(false);
    }
    let Some(h) = lot.water_at(p)? else {
        return Ok(false);
    };
    Ok(h > f64::from(lot.floor(p, 0)? as f32))
}

fn tile(p: LotPoint) -> [i32; 2] {
    [p.x, p.z].map(|v| i32::from(v as i32 as i8))
}

fn reach(flags: u32) -> Result<f32, Unsupported> {
    let animal = !oh_formats::species_definitions::is_human(flags);
    let mut reach = 1.75;
    if animal {
        if let Some([_, back, _]) =
            crate::resources::steering_dimensions(flags).map_err(|_| Unsupported)?
        {
            reach = back * if flags & 0xcf00 == 0x200 { 0.6 } else { 0.3 };
        }
    }
    Ok(reach)
}

impl SavedSearchWorld<'_> {
    fn selected_water(
        &self,
        at @ [x, _, z]: [f32; 3],
        include_sea: bool,
    ) -> Result<Option<Water<'_>>, Unsupported> {
        let level = self.sea_level.unwrap_or(-100.);
        if self.ground_sample([x, z], 0, true, false, false)? <= level
            && self.lot_containing(x, z)?.is_none()
        {
            return Ok(Some(Water::Ocean(level)));
        }
        if let Some((index, _)) = self.pond_at(x, z, true)? {
            return Ok(Some(Water::Pond(index)));
        }
        let Some(lot) = self.lot_containing(x, z)? else {
            return Ok(None);
        };
        let p = lot.local(at);
        if flooded(lot, p)?
            || include_sea && self.ground_sample([p.x, p.z], 0, true, false, false)? < level
        {
            return Ok(Some(Water::Lot(lot)));
        }
        let base = lot.floor_level(p)?;
        Ok(lot
            .pool_covers_sector(tile(p), base + 1, 15)?
            .then_some(Water::Pool(lot, base + 1)))
    }

    pub(crate) fn near_shore(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        flags: u32,
    ) -> Result<bool, Unsupported> {
        let reach = reach(flags)?;
        let Some(target) = self.selected_water(to, false)? else {
            return Ok(false);
        };
        let [x, y, z] = from;
        let [dx, dy, dz] = [0, 1, 2].map(|i| to[i] - from[i]);
        let length = (dz * dz + dy * dy + dx * dx).sqrt();
        if !length.is_finite() {
            return Ok(false);
        }
        let step = if length > 0.01 {
            (1. / length).clamp(0.001, 1.)
        } else {
            1.
        };
        let at = |t: f32| [x + dx * t, z + dz * t];
        let mut scale = step;
        let mut previous = [x, z];
        for _ in 0..length.ceil() as usize {
            let sample @ [u, v] = at(scale);
            let (mut position, mut drop) = (previous, 0_f32);
            let hit = match target {
                Water::Ocean(h) => self.ground_sample(sample, 0, true, false, false)? < h,
                Water::Pond(i) => self.pond_at(u, v, true)?.is_some_and(|(id, _)| id == i),
                Water::Pool(lot, level) => {
                    let p = lot.local([u, 0., v]);
                    if !lot.contains(p) {
                        return Ok(false);
                    }
                    let [i, j] = tile(p);
                    (0..lot.width as i32).contains(&i)
                        && (0..lot.depth as i32).contains(&j)
                        && matches!(lot.foundation_kind([i, j], level)?, Some(3 | 6))
                }
                Water::Lot(lot) => {
                    let p = lot.local([u, 0., v]);
                    if !lot.contains(p) {
                        return Ok(false);
                    }
                    let hit = flooded(lot, p)?;
                    if hit && !oh_formats::species_definitions::is_human(flags) {
                        let start = at(scale - step);
                        let mut surface = p;
                        if let Some(t) = boundary(lot, start, sample)? {
                            position = between(start, sample, t);
                            let [a, b] = between(start, sample, t + 0.05);
                            surface = lot.local([a, 0., b]);
                        }
                        drop = (y - lot.water_height(surface)? as f32).max(0.);
                    }
                    hit
                }
            };
            let [a, b] = position;
            if (b - z) * (b - z) + (a - x) * (a - x) + drop * drop >= reach * reach {
                return Ok(false);
            }
            if hit {
                return Ok(true);
            }
            scale += step;
            previous = sample;
        }
        Ok(false)
    }
}

fn between([x, z]: [f32; 2], [u, v]: [f32; 2], t: f32) -> [f32; 2] {
    [(u - x) * t + x, (v - z) * t + z]
}

fn boundary(lot: &LotView, [x, z]: [f32; 2], [u, v]: [f32; 2]) -> Result<Option<f32>, Unsupported> {
    let a = lot.local([x, 0., z]);
    let b = lot.local([u, 0., v]);
    if flooded(lot, a)? || !flooded(lot, b)? {
        return Ok(None);
    }
    let (mut lo, mut hi) = (0_f32, 1_f32);
    for _ in 0..8 {
        if hi - lo < 0.005 {
            break;
        }
        let mid = (lo + hi) * 0.5;
        let [x, z] = between([a.x, a.z], [b.x, b.z], mid);
        if flooded(lot, LotPoint { x, y: 0., z })? {
            hi = mid
        } else {
            lo = mid
        }
    }
    Ok(Some(lo))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn entry_height_can_be_sampled_beyond_the_last_dry_point() {
        assert_eq!(between([10., -2.], [14., 2.], 0.5), [12., 0.]);
        assert_eq!(between([10., -2.], [14., 2.], 1.25), [15., 3.]);
    }
}
