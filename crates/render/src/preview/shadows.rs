use anyhow::{ensure, Context, Result};
use glam::{Mat4, Vec3};

use super::view::{CameraView, FOV_Y};

pub(super) const CASCADES: usize = 3;
const BLEND_FRACTION: f32 = 0.12;

/// Settings for three texel-snapped directional depth maps.
#[derive(Clone, Copy, Debug)]
pub struct CascadeSettings {
    pub resolution: u32,
    pub max_distance: f32,
    /// Logarithmic weight in the split calculation. Zero is a linear split.
    pub split_weight: f32,
    /// Additional extent toward the light for casters outside the camera frustum.
    pub caster_margin: f32,
}

impl Default for CascadeSettings {
    fn default() -> Self {
        Self {
            resolution: 1024,
            max_distance: 64.,
            split_weight: 0.55,
            caster_margin: 24.,
        }
    }
}

impl CascadeSettings {
    pub(super) fn validate(self) -> Result<()> {
        ensure!(self.resolution >= 16, "shadow maps are too small");
        ensure!(
            self.max_distance.is_finite() && self.max_distance > 0.,
            "invalid shadow distance"
        );
        ensure!(
            (0. ..=1.).contains(&self.split_weight),
            "invalid cascade split weight"
        );
        ensure!(
            self.caster_margin.is_finite() && self.caster_margin >= 0.,
            "invalid caster margin"
        );
        Ok(())
    }
}

/// One overlapping shadow cascade in camera depth and light clip space.
#[derive(Clone, Copy, Debug)]
pub struct Cascade {
    pub near: f32,
    pub far: f32,
    pub blend_start: f32,
    pub texel_size: f32,
    pub projection: [[f32; 4]; 4],
}

/// Fits camera depth slices to stable directional projections.
///
/// The light vector points toward the source. A camera whose entire frustum
/// starts beyond the shadow distance has no cascades.
pub fn camera_cascades(
    camera: &CameraView,
    toward_light: [f32; 3],
    settings: CascadeSettings,
) -> Result<Option<[Cascade; CASCADES]>> {
    settings.validate()?;
    let light = Vec3::from_array(toward_light)
        .try_normalize()
        .context("invalid light direction")?;
    let [near, far] = camera.depths;
    let far = far.min(settings.max_distance);
    if far <= near {
        return Ok(None);
    }
    let up = if light.y.abs() > 0.95 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let right = up.cross(light).normalize();
    let up = light.cross(right);
    let eye = Vec3::from_array(camera.eye());
    let side = (FOV_Y * 0.5).tan() * camera.aspect.hypot(1.);
    let mut previous_split = near;
    let mut previous_blend = near;
    let cascades = std::array::from_fn(|index| {
        let fraction = (index + 1) as f32 / CASCADES as f32;
        let linear = near + (far - near) * fraction;
        let logarithmic = near * (far / near).powf(fraction);
        let end = if index + 1 == CASCADES {
            far
        } else {
            linear + (logarithmic - linear) * settings.split_weight
        };
        let start = previous_blend;
        let blend_start = end - (end - previous_split) * BLEND_FRACTION;
        previous_split = end;
        previous_blend = blend_start;

        // A sphere keeps the extent unchanged when the camera rotates.
        let center = eye + camera.direction * (0.5 * (start + end));
        let extent = (0.5 * (end - start)).hypot(end * side);
        // Reserve one texel on each side so snapping cannot clip slice corners.
        let resolution = settings.resolution as f32;
        let radius = (extent * resolution / (resolution - 2.) * 16.).ceil() / 16.;
        let texel = 2. * radius / resolution;
        let snap = |value: f32| (value / texel).round() * texel;
        let center =
            right * snap(center.dot(right)) + up * snap(center.dot(up)) + light * center.dot(light);
        let camera = Mat4::look_at_rh(
            center + light * (radius + settings.caster_margin),
            center,
            up,
        );
        let clip = Mat4::orthographic_rh(
            -radius,
            radius,
            -radius,
            radius,
            0.,
            2. * radius + settings.caster_margin,
        );
        Cascade {
            near: start,
            far: end,
            blend_start,
            texel_size: texel,
            projection: (clip * camera).to_cols_array_2d(),
        }
    });
    ensure!(
        cascades
            .iter()
            .flat_map(|cascade| cascade.projection.iter().flatten())
            .all(|value| value.is_finite()),
        "shadow projection overflow"
    );
    Ok(Some(cascades))
}
