//! Physical screen coordinates. Points outside the viewport remain projectable.
use super::{
    cross, difference, dot, length, unit, Point, Reader, SavedCameraView, ScreenCameraPlanes,
    WORLD_FOV,
};
use crate::saved_native_reader::{display_pose, READERS};

#[derive(Clone, Copy)]
struct Projection {
    eye: Point,
    axes: [Point; 3],
    offset: [f32; 2],
    slope: [f32; 2],
    pixels: [f32; 2],
}

impl Projection {
    fn script(camera: SavedCameraView, pixels: [f32; 2], offset: [f32; 2], fov: f32) -> Self {
        let forward = unit(difference(camera.target, camera.eye));
        let vertical = if forward[1].abs() > 0.999 {
            [0., 0., 1.]
        } else {
            [0., 1., 0.]
        };
        let right = unit(cross(forward, vertical));
        let tan = (fov * 0.5).tan();
        Self {
            eye: camera.eye,
            axes: [right, cross(right, forward), forward],
            offset,
            slope: [tan, tan * pixels[1] / pixels[0]],
            pixels,
        }
    }

    /// The renderer exports unit left/right/bottom/top/near/far planes.
    /// Dividing by their transverse components recovers the shifted lens.
    fn manual(view: ScreenCameraPlanes, pixels: [f32; 2]) -> Option<Self> {
        let [left, right, bottom, top, near, _] = view.planes;
        let normal = |[x, y, z, _]: [f32; 4]| [x, y, z];
        let forward = normal(near);
        let side = |plane| {
            let n = normal(plane);
            let depth = dot(n, forward);
            let axis = difference(n, forward.map(|v| v * depth));
            let scale = length(axis);
            (unit(axis), depth / scale, plane[3] / scale)
        };
        let (x, l, lo) = side(left);
        let (_, r, ro) = side(right);
        let (y, b, bo) = side(bottom);
        let (_, t, _) = side(top);
        let depth = -(lo + ro) / (l + r);
        let eye = std::array::from_fn(|i| {
            forward[i] * depth - (lo + depth * l) * x[i] - (bo + depth * b) * y[i]
        });
        let slope = [(l + r) * 0.5, (b + t) * 0.5];
        if !slope.iter().all(|v| v.is_finite() && *v > 0.) || !eye.into_iter().all(f32::is_finite) {
            return None;
        }
        Some(Self {
            eye,
            axes: [x, y, forward],
            offset: [(r - l) * 0.5, (t - b) * 0.5],
            slope,
            pixels,
        })
    }

    fn from_reader(reader: &Reader, viewport: Option<[f32; 2]>) -> Option<Self> {
        let visible = &reader.camera_visibility;
        let pixels = viewport.or_else(|| visible.projection.map(|p| p.pixels))?;
        if let Some(view) = visible.manual {
            return Self::manual(view, pixels);
        }
        Some(Self::script(
            reader.applied_camera?,
            pixels,
            reader.camera_shake.offset,
            super::super::photo::lens(reader).unwrap_or(WORLD_FOV),
        ))
    }

    fn project(self, point: Point) -> Option<[f32; 2]> {
        let relative = difference(point, self.eye);
        let depth = dot(relative, self.axes[2]);
        let ndc = |i: usize| {
            (dot(relative, self.axes[i]) - self.offset[i] * depth) / self.slope[i] / depth.max(1e-5)
        };
        let out = [
            (1. + ndc(0)) * self.pixels[0] * 0.5,
            (1. - ndc(1)) * self.pixels[1] * 0.5,
        ];
        out.into_iter().all(f32::is_finite).then_some(out)
    }
}

fn project(owner: Option<u64>, offset: Point) -> Option<[f32; 2]> {
    let viewport = crate::windows::scene_dimensions();
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let point = if let Some(id) = owner {
        let origin = display_pose(reader, id).ok()??.position;
        std::array::from_fn(|i| origin[i] + offset[i])
    } else {
        offset
    };
    Projection::from_reader(reader, viewport)?.project(point)
}

/// # Safety
/// A non-null managed output must be writable for one Vector2.
#[allow(unsafe_code)]
pub(crate) unsafe fn position(
    owner: Option<u64>,
    offset: Point,
    out: *mut core::ffi::c_void,
) -> i8 {
    if out.is_null() {
        return 0;
    }
    let value = project(owner, offset);
    // SAFETY: The caller lends a two-float output on both success and failure.
    unsafe {
        out.cast::<[f32; 2]>()
            .write_unaligned(value.unwrap_or_default())
    };
    i8::from(value.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_origin_and_unclipped_projection_match_a_shifted_lens() {
        let camera = SavedCameraView {
            eye: [0.; 3],
            target: [0., 0., -1.],
        };
        let mut projection =
            Projection::script(camera, [800., 400.], [0.; 2], std::f32::consts::FRAC_PI_2);
        assert_eq!(projection.project([0., 0., -2.]), Some([400., 200.]));
        assert_eq!(projection.project([3., 1., -2.]), Some([1000., 0.]));
        projection.offset = [0.5, -0.25];
        assert_eq!(projection.project([1., -0.5, -2.]), Some([400., 200.]));
        assert!(projection.project([1., 0., 1.]).unwrap()[0] > 800.);
        assert!(projection.project([f32::NAN, 0., 0.]).is_none());
    }

    #[test]
    fn manual_planes_recover_eye_and_asymmetric_window() {
        let camera = SavedCameraView {
            eye: [2., 3., 4.],
            target: [2., 3., 3.],
        };
        let pixels = [800., 400.];
        let offset = [0.1, -0.2];
        let a = Projection::script(camera, pixels, offset, WORLD_FOV);
        let mut planes = super::super::tests::projection()
            .frustum(camera, false, offset)
            .unwrap();
        planes.planes.rotate_left(2);
        let b = Projection::manual(planes, pixels).unwrap();
        let point = [1., 4., -2.];
        for (a, b) in a
            .project(point)
            .unwrap()
            .into_iter()
            .zip(b.project(point).unwrap())
        {
            assert!((a - b).abs() < 0.002);
        }
    }
}
