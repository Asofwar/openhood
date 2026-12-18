//! Picking over detailed lots in the mounted world.

use std::{collections::HashMap, ffi::c_void, sync::Arc};

use anyhow::{anyhow, Context, Result};
use oh_world::lot_detail::Status;

use super::LotView;
use crate::{
    display_levels, lot_walls, save_handles,
    saved_native_reader::{display_level, record_unimplemented, sight, READERS},
    scene_ray::{self, FloorLot, WallBox},
};

type Point = [f32; 3];

#[derive(Clone, Copy)]
struct Hit {
    distance: f32,
    lot: u64,
    ends: Option<[Point; 2]>,
}

fn flat(floors: &impl FloorLot, level: i32, [x, z]: [i32; 2]) -> bool {
    if level == 0 {
        return true;
    }
    let (x, z) = (x as f32, z as f32);
    let Some(y) = floors.floor(level, [x, z]) else {
        return false;
    };
    [[x + 1., z], [x, z + 1.], [x + 1., z + 1.]]
        .into_iter()
        .all(|p| floors.floor(level, p).is_some_and(|h| (h - y).abs() < 0.05))
}

fn endpoints(floors: &impl FloorLot, wall: &WallBox, [x, _, z]: Point) -> Option<[Point; 2]> {
    let at = |p: [f32; 2]| {
        let height = lot_walls::extended_floor(floors.levels(), wall.level, |level| {
            floors.floor(level, p).map(|h| h as f32)
        })?;
        Some([p[0], height, p[1]])
    };
    let a = at(wall.a)?;
    let b = at(wall.b)?;
    let reverse = (b[0] - x) * (a[2] - z) > (b[2] - z) * (a[0] - x);
    Some(if reverse { [b, a] } else { [a, b] })
}

fn cast(pixel: [i32; 2], wall: bool) -> Result<Option<[Point; 3]>> {
    let Some(size) = crate::windows::scene_client_size() else {
        return Ok(None);
    };
    let Some(package) = crate::save_resource_scope::active_package()? else {
        return Ok(None);
    };
    // A detail query may call back into the reader. Collect candidates
    // before leaving its lock and never hold the lock across a scene call.
    let (ray, sea, lots) = {
        let readers = READERS
            .lock()
            .map_err(|_| anyhow!("saved reader lock poisoned"))?;
        let Some(reader) = readers.active.as_ref() else {
            return Ok(None);
        };
        let Some(ray) = reader.camera_visibility.window_ray(reader, pixel, size) else {
            return Ok(None);
        };
        let Some(routing) = reader.routing.as_ref() else {
            return Ok(None);
        };
        let segment = [ray.origin, ray.at(ray.length)];
        let lots = routing
            .lots
            .iter()
            .filter_map(|lot| {
                let local = segment.map(|p| lot.world_to_local(p));
                (reader.lot_ids.contains(&lot.id())
                    && sight::near_lot(local, lot.local_bounds(), sight::LOT_BUILD_REACH))
                .then_some(lot.id())
            })
            .collect::<Vec<_>>();
        (ray, routing.sea_level, lots)
    };
    let mut best: Option<Hit> = None;
    let mut modes = HashMap::new();
    for id in lots {
        let Some(floors) = save_handles::puddle_lot(Arc::clone(&package), id, sea)? else {
            continue;
        };
        let top = display_levels::with_lot(id, || display_level::load(&package, id), |d| d.current)
            .context("lot display level")?;
        if wall {
            let local = ray.in_frame(floors.frame());
            let end = local.at(ray.length);
            for surface in floors.wall_boxes(&mut modes)? {
                if surface.level > top {
                    continue;
                }
                let Some(t) = scene_ray::box_hit(local.origin, end, &surface) else {
                    continue;
                };
                let distance = t * ray.length;
                if best.is_some_and(|hit| hit.distance <= distance) {
                    continue;
                }
                let ends =
                    endpoints(&floors, &surface, local.at(distance)).context("wall vertices")?;
                best = Some(Hit {
                    distance,
                    lot: id,
                    ends: Some(ends),
                });
            }
        } else {
            let view = LotView::read(&package, id).context("floor lot")?;
            let mut failed = false;
            let distance = scene_ray::lot_hit_where(ray, &floors, |level, tile, sector, _| {
                level <= top
                    && flat(&floors, level, tile)
                    && view
                        .placement_floor(tile, level, sector)
                        .unwrap_or_else(|_| {
                            failed = true;
                            false
                        })
            });
            if failed {
                return Err(anyhow!("missing floor sector"));
            }
            if let Some(distance) = distance.filter(|&t| best.map_or(true, |hit| t < hit.distance))
            {
                best = Some(Hit {
                    distance,
                    lot: id,
                    ends: None,
                });
            }
        }
    }
    let Some(hit) = best else { return Ok(None) };
    if !wall && crate::saved_lot_detail::status(hit.lot, 0, 0).status != Status::Complete as i32 {
        return Ok(None);
    }
    let [a, b] = hit.ends.unwrap_or_default();
    Ok(Some([ray.at(hit.distance), a, b]))
}

/// # Safety
/// Each supplied output points to a writable managed Vector3 for this call.
#[allow(unsafe_code)]
pub(crate) unsafe fn pick(x: i32, y: i32, out: &[*mut c_void]) -> i8 {
    if !matches!(out.len(), 1 | 3) || out.iter().any(|p| p.is_null()) {
        return 0;
    }
    let wall = out.len() == 3;
    let values = match cast([x, y], wall) {
        Ok(Some(hit)) => hit,
        Ok(None) => return 0,
        Err(_) => {
            record_unimplemented(if wall {
                "World_PickWallAtWindowPoint"
            } else {
                "World_PickFloorAtWindowPoint"
            });
            return 0;
        }
    };
    for (&destination, point) in out.iter().zip(values) {
        // SAFETY: The binding passes one or three checked Vector3 references.
        unsafe { destination.cast::<Point>().write_unaligned(point) };
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Deck;
    impl FloorLot for Deck {
        fn dimensions(&self) -> [u32; 2] {
            [1, 1]
        }
        fn levels(&self) -> [i32; 2] {
            [0, 1]
        }
        fn floor(&self, level: i32, [x, _]: [f32; 2]) -> Option<f64> {
            Some(f64::from(level * 3) + f64::from(x) * 0.1)
        }
        fn has_floor(&self, _: i32, _: [i32; 2], _: u8) -> bool {
            true
        }
        fn frame(&self) -> ([f32; 3], f32) {
            ([10., 2., 20.], 0.)
        }
    }

    #[test]
    fn skips_a_sloped_upper_floor_and_returns_world_hit() {
        let ray = scene_ray::Ray::view([10.5, 8., 20.5], [10.5, 0., 20.5]).unwrap();
        let t = scene_ray::lot_hit_where(ray, &Deck, |level, tile, _, _| flat(&Deck, level, tile))
            .unwrap();
        assert!((ray.at(t)[1] - 2.05).abs() < 1e-5);
    }

    #[test]
    fn opposite_wall_faces_reverse_endpoints_in_lot_space() {
        let wall = WallBox {
            a: [0., 0.],
            b: [1., 0.],
            bottom: 0.,
            top: 3.,
            level: 0,
            exact_top: true,
        };
        let ends = endpoints(&Deck, &wall, [0.5, 2., 0.075]).unwrap();
        assert_eq!(ends, [[0., 0., 0.], [1., 0.1, 0.]]);
        assert_eq!(
            endpoints(&Deck, &wall, [0.5, 2., -0.075]),
            Some([ends[1], ends[0]])
        );
    }
}
