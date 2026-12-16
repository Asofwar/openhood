//! The tether limits the horizontal orbit centre. The camera can still turn,
//! zoom, and move within the region while the attached object moves.
use super::super::lot_state::houseboat;
use super::{apply_pose, map, travel, Reader, READERS};

#[derive(Clone, Copy)]
pub(super) enum Tether {
    Object(u64),
    Lot(u64, [f32; 2]),
}

fn dimensions(id: u64, entry: &'static str) -> Option<[f32; 2]> {
    super::super::lot_state::kind(id, entry, |lot| lot.dimensions)
        .flatten()
        .flatten()
        .map(|d| d.map(|n| n as f32))
}

fn replace(value: Option<Tether>) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(r) = readers
        .active
        .as_mut()
        .filter(|r| r.camera_controller_type == super::MAIN_CONTROLLER)
    else {
        return false;
    };
    r.camera_controls.tether = value.filter(|kind| match kind {
        Tether::Object(id) => r.world.handle_for_guid(*id).is_some(),
        Tether::Lot(id, _) => r.lot_ids.contains(id),
    });
    true
}

pub(crate) fn lot(id: u64, immediate: bool) {
    let tether = dimensions(id, "Camera_TetherToLot").map(|d| Tether::Lot(id, d));
    if replace(tether) && immediate {
        travel::finish()
    }
}
pub(crate) fn object(id: u64) {
    replace(Some(Tether::Object(id)));
}
pub(crate) fn clear() {
    replace(None);
}

fn nearest([x, y, z]: [f32; 3], [width, depth]: [f32; 2]) -> [f32; 3] {
    [x.clamp(0., width), y, z.clamp(0., depth)]
}

fn correction(centre: [f32; 3], point: [f32; 3], radius: f32) -> Option<[f32; 2]> {
    let x = point[0] - centre[0];
    let z = point[2] - centre[2];
    let d = (x * x + z * z).sqrt();
    if d <= f32::EPSILON || d <= radius {
        return None;
    }
    let fraction = (d - radius) / d;
    Some([x * fraction, z * fraction])
}

pub(super) fn constrain(r: &mut Reader) {
    let (Some(tether), Some(mut view), Some(tuning)) = (
        r.camera_controls.tether,
        r.applied_camera,
        r.camera_tuning.get(&0),
    ) else {
        return;
    };
    let t = &tuning.values;
    if t.len() != 95 || r.camera_travel.is_some() {
        return;
    }
    let centre = r.camera_transition.centre(view);
    let zoom = r.camera_transition.zoom(view);
    let u = if t[52] == t[49] {
        0.
    } else {
        (zoom - t[49]) / (t[52] - t[49])
    };
    let (point, start) = match tether {
        Tether::Object(id) => {
            let Some(pose) = r.world.world_pose(id) else {
                if r.world.handle_for_guid(id).is_none() {
                    r.camera_controls.tether = None
                }
                return;
            };
            (pose.transform_point([0.; 3]), 65)
        }
        Tether::Lot(id, size) => {
            let Some(frame) = r
                .routing
                .as_ref()
                .and_then(|w| w.lots.iter().find(|l| l.id() == id))
            else {
                return;
            };
            let local = frame.world_to_local(houseboat::to_world(r, id, centre));
            let edge = nearest(local, size);
            if edge == local {
                return;
            }
            (houseboat::to_display(r, id, frame.local_to_world(edge)), 67)
        }
    };
    let radius = t[start] + (t[start + 1] - t[start]) * u;
    if let Some([x, z]) = correction(centre, point, radius) {
        for p in [&mut view.eye, &mut view.target] {
            p[0] += x;
            p[2] += z;
        }
        apply_pose(r, view.eye, view.target);
    }
}

pub(crate) fn focus(id: u64, zoom: f32, pitch: f32, seconds: f32, build: Option<f32>) {
    let name = if build.is_some() {
        "Camera_FocusOnLotForBuildBuy"
    } else {
        "Camera_FocusOnLot"
    };
    let Some(size) = dimensions(id, name) else {
        return;
    };
    let destination = {
        let Ok(readers) = READERS.lock() else { return };
        let Some(r) = readers
            .active
            .as_ref()
            .filter(|r| r.camera_controller_type == super::MAIN_CONTROLLER)
        else {
            return;
        };
        let (Some(view), Some(world)) = (r.applied_camera, r.routing.as_ref()) else {
            return;
        };
        let Some(frame) = world.lots.iter().find(|l| l.id() == id) else {
            return;
        };
        let local =
            frame.world_to_local(houseboat::to_world(r, id, r.camera_transition.centre(view)));
        if correction(local, nearest(local, size), build.unwrap_or(0.)).is_some() {
            let mut p = frame.local_to_world([size[0] * 0.5, 0., size[1] * 0.5]);
            if let Some(y) = world.heightmap.sample_height(p[0], p[2]) {
                p[1] = y;
            }
            Some(houseboat::to_display(r, id, p))
        } else {
            if build.is_some()
                && r.camera_tuning
                    .get(&0)
                    .and_then(|t| t.values.get(51))
                    .is_some_and(|&limit| r.camera_transition.zoom(view) <= limit)
            {
                return;
            }
            None
        }
    };
    if let Some(p) = destination {
        travel::request(None, p, seconds, true)
    }
    map::lerp(zoom, pitch, -100., seconds);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagonal_clearance_is_round_and_retains_elevation() {
        let p = [13., 44., 14.];
        let edge = nearest(p, [10., 10.]);
        assert_eq!(edge, [10., 44., 10.]);
        assert_eq!(correction(p, edge, 5.), None);
        assert_eq!(correction(p, edge, 2.5), Some([-1.5, -2.]));
        assert_eq!(correction(p, [13., 0., 14.], 0.), None);
    }
}
