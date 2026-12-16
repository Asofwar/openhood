//! World editor parcels are sampled in their own frame before publication.
use super::super::{lot_state::lifecycle, ponds::SavedWater, READERS};
use crate::{pond_water, save_resource_scope};
use oh_dbpf::Tgi;

type Box2 = [[f32; 2]; 4];

fn overlaps(a: Box2, b: Box2) -> bool {
    for corners in [a, b] {
        for i in [1, 2] {
            let [u, v] = [0, 1].map(|j| corners[i][j] - corners[0][j]);
            let interval = |vertices: Box2| {
                let p = vertices.map(|[x, y]| x * u + y * v);
                [
                    p.into_iter().fold(f32::INFINITY, f32::min),
                    p.into_iter().fold(f32::NEG_INFINITY, f32::max),
                ]
            };
            let [a0, a1] = interval(a);
            let [b0, b1] = interval(b);
            if a1 <= b0 || b1 <= a0 {
                return false;
            }
        }
    }
    true
}

fn corners([x0, z0, x1, z1]: [f32; 4]) -> Box2 {
    [[x0, z0], [x1, z0], [x0, z1], [x1, z1]]
}

pub(crate) fn parcel(keys: [Tgi; 3], center: [f32; 3], turn: i32) -> Option<u64> {
    let [size, category, _] = keys;
    let [width, depth] = [size.type_id, size.group];
    if size.instance != 0
        || category.instance != 0
        || category.type_id > 2
        || [width, depth].into_iter().any(|n| !(4..=64).contains(&n))
        || !center.iter().all(|n| n.is_finite())
    {
        return None;
    }

    let heading = turn.rem_euclid(8) as f32 * std::f32::consts::FRAC_PI_4;
    let (s, c) = heading.sin_cos();
    let [w, d] = [width as f32, depth as f32];
    let x0 = center[0] - (w * c + d * s) * 0.5;
    let z0 = center[2] - (d * c - w * s) * 0.5;
    let world = |[x, z]: [f32; 2]| [x0 + x * c + z * s, z0 + z * c - x * s];
    let area = corners([-0.5, -0.5, w + 0.5, d + 0.5]).map(world);
    let package = save_resource_scope::active_package().ok()??;
    let (owner, origin, heights) = {
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        let routing = reader.routing.as_ref()?;
        let [min_x, min_z, max_x, max_z] = routing.extents?;
        if area
            .iter()
            .any(|&[x, z]| x < min_x || z < min_z || x > max_x || z > max_z)
        {
            return None;
        }
        for other in &routing.lots {
            let footprint = corners(other.local_bounds()).map(|[x, z]| {
                let [x, _, z] = other.local_to_world([x, 0., z]);
                [x, z]
            });
            if overlaps(area, footprint) {
                return None;
            }
        }
        let water = SavedWater::new(reader, routing, Some(&package));
        let mut heights = Vec::with_capacity(((width + 1) * (depth + 1)) as usize);
        let base = routing.heightmap.sample_height(x0, z0)?;
        for x in 0..=width {
            for z in 0..=depth {
                let point = world([x as f32, z as f32]);
                let y = routing.heightmap.sample_height(point[0], point[1])?;
                if routing
                    .roads
                    .as_ref()
                    .is_some_and(|roads| roads.on_road(point))
                    || pond_water::terrain_water(&water, point, y).is_some()
                {
                    return None;
                }
                heights.push(y - base);
            }
        }
        (reader.handle, [x0, base, z0], heights)
    };
    lifecycle::create_land(
        &package,
        owner,
        origin,
        [width, depth],
        [category.type_id, category.group],
        heading,
        &heights,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_plots_overlap_even_without_a_contained_corner() {
        let a = corners([-6., -1., 6., 1.]);
        assert!(overlaps(a, corners([-1., -5., 1., 5.])));
        assert!(!overlaps(a, corners([-1., 1., 1., 5.])));
        assert!(overlaps(a, [[0., -2.], [2., 0.], [-2., 0.], [0., 2.]]));
        assert!(!overlaps(a, [[0., 2.], [2., 4.], [-2., 4.], [0., 6.]]));
    }
}
