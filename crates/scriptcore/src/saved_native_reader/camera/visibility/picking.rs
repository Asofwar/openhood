//! Reconstruct the scene projection from the same six planes used for culling.

use super::{cross, dot, unit, Point, Reader, ScreenCameraPlanes, Visibility};
use crate::scene_ray::Ray;

fn normal([x, y, z, _]: [f32; 4]) -> Point {
    [x, y, z]
}

// The original manual-camera binding supplies planes without an explicit
// pose. Perspective side planes meet at the camera eye.
fn intersect([a, b, c]: [[f32; 4]; 3]) -> Option<Point> {
    let [u, v, w] = [a, b, c].map(normal);
    let [vw, wu, uv] = [cross(v, w), cross(w, u), cross(u, v)];
    let det = dot(u, vw);
    (det.abs() > f32::EPSILON)
        .then(|| std::array::from_fn(|i| -(a[3] * vw[i] + b[3] * wu[i] + c[3] * uv[i]) / det))
}

fn ray(
    planes: ScreenCameraPlanes,
    eye: Option<Point>,
    [x, y]: [i32; 2],
    [width, height]: [f32; 2],
) -> Option<Ray> {
    let [near, far, left, right, bottom, top] = planes.planes;
    let eye = eye.or_else(|| intersect([left, right, bottom]))?;
    let forward = normal(near);
    let axis = |a, b| {
        let [u, v] = [a, b].map(normal);
        let d = dot(u, forward);
        let axis = unit(std::array::from_fn(|i| u[i] - d * forward[i]));
        let scale = d / dot(axis, u) - dot(v, forward) / dot(axis, v);
        axis.map(|n| n * scale)
    };
    let horizontal = axis(left, right);
    let vertical = axis(bottom, top);
    let u = (x as f32 + 0.5) / width - 0.5;
    let v = 0.5 - (y as f32 + 0.5) / height;
    let direction = unit(std::array::from_fn(|i| {
        forward[i] + horizontal[i] * u + vertical[i] * v
    }));
    let length = dot(normal(far), eye) + far[3];
    (length.is_finite() && length > 0. && direction.into_iter().all(f32::is_finite)).then_some(
        Ray {
            origin: eye,
            direction,
            length,
        },
    )
}

impl Visibility {
    pub(in crate::saved_native_reader) fn window_ray(
        &self,
        reader: &Reader,
        pixel: [i32; 2],
        size: [f32; 2],
    ) -> Option<Ray> {
        if let Some(view) = self.manual {
            ray(view, self.manual_pose.map(|camera| camera.eye), pixel, size)
        } else {
            let camera = reader.applied_camera?;
            ray(
                self.script_view(camera, reader).ok()?,
                Some(camera.eye),
                pixel,
                size,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_pixel_uses_optical_axis_and_top_left_inverts_y() {
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let planes = ScreenCameraPlanes {
            planes: [
                [0., 0., -1., 4.],
                [0., 0., 1., 15.],
                [s, 0., -s, 5. * s],
                [-s, 0., -s, 5. * s],
                [0., s, -s, 5. * s],
                [0., -s, -s, 5. * s],
            ],
        };
        let centre = ray(planes, None, [1, 1], [3., 3.]).unwrap();
        assert!((centre.origin[2] - 5.).abs() < 1e-5);
        assert!((centre.length - 20.).abs() < 1e-5);
        assert_eq!(centre.direction, [0., 0., -1.]);
        let corner = ray(planes, Some(centre.origin), [0, 0], [3., 3.]).unwrap();
        assert!(corner.direction[0] < 0. && corner.direction[1] > 0.);
        assert!((corner.direction[0] / corner.direction[2] - 2. / 3.).abs() < 1e-5);
    }
}
