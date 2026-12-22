//! The simulation keeps the lot in its stationary world frame. The displayed
//! deck is attached to a hull. Camera tracking uses the hull frame itself.
use super::super::{Reader, READERS};
use std::ffi::c_void;

type Point = [f32; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    origin: Point,
    axes: [Point; 3],
}

impl Frame {
    const IDENTITY: Self = Self {
        origin: [0.; 3],
        axes: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
    };

    fn lot(origin: Point, heading: f32) -> Self {
        let (s, c) = heading.sin_cos();
        Self {
            origin,
            axes: [[c, 0., -s], [0., 1., 0.], [s, 0., c]],
        }
    }
    fn vector(self, v: Point) -> Point {
        std::array::from_fn(|i| {
            self.axes[0][i] * v[0] + self.axes[1][i] * v[1] + self.axes[2][i] * v[2]
        })
    }
    fn point(self, v: Point) -> Point {
        let rotated = self.vector(v);
        std::array::from_fn(|i| self.origin[i] + rotated[i])
    }
    fn inverse(self) -> Self {
        let mut inv = Self {
            origin: [0.; 3],
            axes: std::array::from_fn(|i| self.axes.map(|axis| axis[i])),
        };
        inv.origin = inv.vector(self.origin.map(|n| -n));
        inv
    }
    fn compose(self, rhs: Self) -> Self {
        Self {
            origin: self.point(rhs.origin),
            axes: rhs.axes.map(|v| self.vector(v)),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Attachment {
    parent: u64,
    offset: Point,
    local: Frame,
}

impl Attachment {
    fn hull(self, r: &Reader) -> Option<Frame> {
        let p = r.world.world_pose(self.parent)?;
        Some(Frame {
            origin: p.transform_point(self.offset),
            axes: [p.x_axis(), p.up, p.z_axis()],
        })
    }
    fn display(self, r: &Reader) -> Frame {
        self.hull(r)
            .map_or(Frame::IDENTITY, |h| h.compose(self.local))
    }
}

fn deck_slot(r: &Reader, parent: u64) -> Option<Point> {
    let key = r.animation_rigs.get(&parent)?.0;
    let data = crate::object_factory::saved_or_catalog(key).ok()??;
    let rig = oh_formats::rig::parse(&data).ok()?;
    let joint = rig
        .bones
        .iter()
        .find(|b| b.name.eq_ignore_ascii_case("_cntm_1_lot"))?;
    let frame = super::super::look_target::object_joint(r, parent, key, joint.hash).ok()??;
    Some(frame.map(|row| row[3]))
}

fn local_frame(lot: Frame, [width, depth]: [u32; 2]) -> Frame {
    let mut local = lot.inverse();
    local.origin[0] -= width as f32 * 0.5;
    local.origin[1] += 0.75;
    local.origin[2] -= depth as f32 * 0.5;
    local
}

fn read_local(id: u64) -> Option<Frame> {
    let p = crate::save_resource_scope::active_package().ok()??;
    let entry = p.entries().iter().find(|e| {
        e.tgi
            == oh_dbpf::Tgi {
                type_id: oh_formats::types::LDES,
                group: 0,
                instance: id,
            }
    })?;
    let data = p.read(entry).ok()?;
    let d = oh_formats::lot::parse_description(&data).ok()?;
    Some(local_frame(Frame::lot(d.origin, d.heading), d.dimensions))
}

fn attachment(r: &Reader, id: u64) -> Option<Attachment> {
    r.lot_state.get(&id)?.attachment
}

pub(crate) fn parent(id: u64) -> u64 {
    READERS
        .lock()
        .ok()
        .and_then(|r| attachment(r.active.as_ref()?, id))
        .map_or(0, |a| a.parent)
}

pub(crate) fn bind(id: u64, object: u64) {
    let saved = if object == 0 { None } else { read_local(id) };
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(r) = readers.active.as_mut().filter(|r| r.lot_ids.contains(&id)) else {
        return;
    };
    if attachment(r, id).map_or(0, |a| a.parent) == object {
        return;
    }
    let new = if object != 0 {
        let Some(local) = saved else {
            super::super::record_unimplemented_in(r, "World_ParentLotToHouseboatImpl");
            return;
        };
        Some(Attachment {
            parent: object,
            local,
            offset: deck_slot(r, object).unwrap_or([0.; 3]),
        })
    } else {
        None
    };
    r.lot_state.entry(id).or_default().attachment = new;
}

pub(in crate::saved_native_reader) fn to_display(r: &Reader, id: u64, p: Point) -> Point {
    attachment(r, id).map_or(p, |a| a.display(r).point(p))
}
pub(in crate::saved_native_reader) fn to_world(r: &Reader, id: u64, p: Point) -> Point {
    attachment(r, id).map_or(p, |a| a.display(r).inverse().point(p))
}

/// Moves a point of the shown world into the frame that the simulation keeps a
/// houseboat's lot in. A lot that is on no hull leaves it alone.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn openhood_point_on_houseboat_v1(lot: u64, point: Option<&mut Point>) {
    let (Some(point), Ok(readers)) = (point, READERS.read()) else {
        return;
    };
    if let Some(reader) = readers.active.as_ref() {
        *point = to_world(reader, lot, *point);
    }
}

/// The optional second output receives a direction, so it skips translation.
///
/// # Safety
/// Non-null output pointers must each point to a managed three-float vector.
#[allow(unsafe_code)]
pub(crate) unsafe fn transform(
    id: u64,
    p: Point,
    forward: Option<Point>,
    point: *mut c_void,
    dir: *mut c_void,
    to_world: bool,
) -> i8 {
    let Some(mut frame) = READERS.lock().ok().and_then(|r| {
        let r = r.active.as_ref()?;
        Some(attachment(r, id)?.display(r))
    }) else {
        return 0;
    };
    if to_world {
        frame = frame.inverse()
    }
    if !point.is_null() {
        // SAFETY: this non-null output is a writable three-float slot.
        unsafe { point.cast::<Point>().write_unaligned(frame.point(p)) }
    }
    if let Some(f) = forward.filter(|_| !dir.is_null()) {
        // SAFETY: the direction output is non-null and the same size as a point.
        unsafe { dir.cast::<Point>().write_unaligned(frame.vector(f)) }
    }
    1
}

#[derive(Clone, Copy)]
pub(in crate::saved_native_reader) struct Tracking {
    id: u64,
    prior: Frame,
}

pub(crate) fn follow(id: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(r) = readers
        .active
        .as_mut()
        .filter(|r| r.camera_controller_type == super::super::camera::MAIN_CONTROLLER)
    else {
        return;
    };
    if let Some(a) = attachment(r, id) {
        r.camera_controls.boat = Some(Tracking {
            id,
            prior: a.hull(r).unwrap_or(Frame::IDENTITY),
        });
    }
}

pub(in crate::saved_native_reader) fn step(r: &mut Reader, transition: bool) {
    let Some(tracking) = r.camera_controls.boat else {
        return;
    };
    let Some(now) = attachment(r, tracking.id).and_then(|a| a.hull(r)) else {
        r.camera_controls.boat = None;
        return;
    };
    if now == tracking.prior {
        return;
    }
    r.camera_controls.boat = Some(Tracking {
        id: tracking.id,
        prior: now,
    });
    if r.camera_map || r.camera_travel.is_some() || transition || r.camera_follow.is_some() {
        return;
    }
    if let Some(view) = r.applied_camera {
        let delta = now.compose(tracking.prior.inverse());
        super::super::camera::apply_pose(r, delta.point(view.eye), delta.point(view.target));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn heading_is_removed_before_placing_a_deck_on_a_rotated_hull() {
        let lot = Frame::lot([100., 4., 50.], std::f32::consts::FRAC_PI_2);
        let hull = Frame::lot([500., 2., 200.], std::f32::consts::PI);
        let display = hull.compose(local_frame(lot, [10, 16]));
        let centre = lot.point([5., 0., 8.]);
        let p = display.point(centre);
        let v = display.vector(lot.vector([0., 0., 1.]));
        for (a, b) in [
            (p, [500., 2.75, 200.]),
            (v, [0., 0., -1.]),
            (display.inverse().point(p), centre),
        ] {
            for i in 0..3 {
                assert!((a[i] - b[i]).abs() < 0.0001);
            }
        }
    }
}
