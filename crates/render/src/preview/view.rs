use anyhow::{ensure, Result};
use glam::{Mat4, Quat, Vec3, Vec4};

pub(super) const FOV_Y: f32 = 45. * std::f32::consts::PI / 180.;

/// World-space camera and its clip planes in wgpu's zero-to-one depth range.
pub struct CameraView {
    eye: [f32; 3],
    pub(super) matrix: [[f32; 4]; 4],
    pub(super) direction: Vec3,
    pub(super) aspect: f32,
    pub(super) depths: [f32; 2],
    planes: [Vec4; 6],
}

impl CameraView {
    /// Builds a 45-degree perspective view using Y as the vertical world axis.
    pub fn look_at(
        eye: [f32; 3],
        target: [f32; 3],
        aspect: f32,
        [near, far]: [f32; 2],
    ) -> Result<Self> {
        let eye = Vec3::from_array(eye);
        let target = Vec3::from_array(target);
        ensure!(
            eye.is_finite()
                && target.is_finite()
                && (target - eye).try_normalize().is_some()
                && aspect.is_finite()
                && aspect > 0.
                && near.is_finite()
                && far.is_finite()
                && near > 0.
                && far > near,
            "invalid camera framing"
        );
        Ok(Self::perspective(eye, target, aspect, near, far))
    }

    pub(super) fn perspective(eye: Vec3, target: Vec3, aspect: f32, near: f32, far: f32) -> Self {
        let direction = (target - eye).normalize();
        let up = if direction.y.abs() > 0.999 {
            Vec3::Z
        } else {
            Vec3::Y
        };
        let matrix =
            Mat4::perspective_rh(FOV_Y, aspect, near, far) * Mat4::look_at_rh(eye, target, up);
        Self::from_projection(eye, direction, aspect, [near, far], matrix)
    }

    pub(super) fn cube_faces(eye: Vec3, world_yaw: f32, [near, far]: [f32; 2]) -> [Self; 6] {
        // Viewed from inside, WebGPU cube faces use a left-handed camera.
        // In DDS face order, the vertical faces have their own up axes.
        let world_to_local = Quat::from_rotation_y(-world_yaw);
        let projection = Mat4::perspective_lh(std::f32::consts::FRAC_PI_2, 1.0, near, far);
        [
            (Vec3::X, Vec3::Y),
            (Vec3::NEG_X, Vec3::Y),
            (Vec3::Y, Vec3::NEG_Z),
            (Vec3::NEG_Y, Vec3::Z),
            (Vec3::Z, Vec3::Y),
            (Vec3::NEG_Z, Vec3::Y),
        ]
        .map(|(forward, up)| {
            let forward = world_to_local * forward;
            let up = world_to_local * up;
            let matrix = projection * Mat4::look_to_lh(eye, forward, up);
            Self::from_projection(eye, forward, 1.0, [near, far], matrix)
        })
    }

    fn from_projection(
        eye: Vec3,
        direction: Vec3,
        aspect: f32,
        depths: [f32; 2],
        matrix: Mat4,
    ) -> Self {
        let rows = matrix.transpose();
        let [x, y, z, w] = [rows.x_axis, rows.y_axis, rows.z_axis, rows.w_axis];
        let planes =
            [w + x, w - x, w + y, w - y, z, w - z].map(|plane| plane / plane.truncate().length());
        Self {
            eye: eye.to_array(),
            matrix: matrix.to_cols_array_2d(),
            direction,
            aspect,
            depths,
            planes,
        }
    }

    /// Returns the position used to measure distance and select detail.
    pub fn eye(&self) -> [f32; 3] {
        self.eye
    }

    /// Tests a world-space bounding sphere against the six view planes.
    pub fn sphere_visible(&self, center: [f32; 3], radius: f32) -> bool {
        let point = Vec3::from_array(center).extend(1.);
        self.planes.iter().all(|plane| plane.dot(point) >= -radius)
    }
}

/// GPU instance data for positive uniform scale and rotation around the Y axis.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Instance {
    position_scale: [f32; 4],
    sin_cos: [f32; 2],
}

impl Instance {
    pub(super) const IDENTITY: Self = Self {
        position_scale: [0., 0., 0., 1.],
        sin_cos: [0., 1.],
    };

    /// Builds a transform around the model's authored origin.
    pub fn new([x, y, z]: [f32; 3], scale: f32, yaw: f32) -> Self {
        let (sin, cos) = yaw.sin_cos();
        Self {
            position_scale: [x, y, z, scale],
            sin_cos: [sin, cos],
        }
    }

    /// Applies the same transform used by the vertex shader.
    pub fn transform_point(&self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        let [sin, cos] = self.sin_cos;
        let [dx, dy, dz, scale] = self.position_scale;
        [
            dx + scale * (cos * x + sin * z),
            dy + scale * y,
            dz + scale * (cos * z - sin * x),
        ]
    }
}
