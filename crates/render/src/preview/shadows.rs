use anyhow::{ensure, Context, Result};
use glam::{Mat4, Vec3};

use super::view::CameraView;

pub(super) const CASCADES: usize = 3;
const BLEND_FRACTION: f32 = 0.12;

/// Fits the separate directional depth map used by distant world terrain.
#[derive(Default)]
pub struct TerrainShadowCamera {
    anchor: Option<Vec3>,
}

impl TerrainShadowCamera {
    /// Returns the light view-projection in WGPU's zero-to-one depth range.
    ///
    /// `toward_light` points toward the source. Its magnitude affects the
    /// light camera position. An invalid fit leaves the retained anchor intact.
    pub fn projection(
        &mut self,
        camera: &CameraView,
        toward_light: [f32; 3],
    ) -> Option<[[f32; 4]; 4]> {
        let target = Vec3::from_array(camera.target());
        let anchor = self
            .anchor
            .filter(|anchor| anchor.distance_squared(target) <= 1.0)
            .unwrap_or(target);
        let distance = Vec3::from_array(camera.eye()).distance(target) + 2.0;
        let p = ((distance - 30.0) / 170.0).clamp(0.0, 1.0);
        let q = ((-camera.direction.y - 0.4) / 0.35)
            .clamp(0.0, 1.0)
            .powf(0.4);
        let raw_span = (distance * (2.0 - 1.2 * p)).max(20.0 - 10.0 * q);
        let span = (raw_span / 5.0).trunc().max(1.0) * 5.0;
        let far = (2.0 * span).max(200.0);
        if !far.is_finite() {
            return None;
        }
        let eye = anchor + Vec3::from_array(toward_light) * (1.0 + span.min(100.0));
        let backward = (eye - anchor).try_normalize()?;
        Vec3::Y.cross(backward).try_normalize()?;
        let half_span = span * 0.5;
        let clip = Mat4::orthographic_rh(-half_span, half_span, -half_span, half_span, 1.0, far);
        let matrix = clip * Mat4::look_at_rh(eye, anchor, Vec3::Y);
        if !matrix.is_finite() {
            return None;
        }
        self.anchor = Some(anchor);
        Some(matrix.to_cols_array_2d())
    }
}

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
    let side = (camera.fov_y * 0.5).tan() * camera.aspect.hypot(1.);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn scene_camera(target_x: f32, distance: f32) -> CameraView {
        CameraView::look_at(
            [target_x, 0.0, distance],
            [target_x, 0.0, 0.0],
            1.0,
            [0.1, 1000.0],
        )
        .unwrap()
    }

    #[test]
    fn cascades_follow_the_camera_fov_and_cover_wide_slice_corners() -> Result<()> {
        let eye = Vec3::new(6., 9., 22.);
        let target = (eye - Vec3::Z).to_array();
        let aspect = 1.6;
        let depths = [0.1, 200.];
        let fit = |camera: CameraView| {
            camera_cascades(&camera, [1., 2., 3.], CascadeSettings::default())?
                .context("expected shadow cascades")
        };
        let with_horizontal_fov = |fov| {
            CameraView::look_at_with_horizontal_fov(eye.to_array(), target, aspect, depths, fov)
        };
        let standard = fit(CameraView::look_at(eye.to_array(), target, aspect, depths)?)?;
        let standard_horizontal = 2. * (22.5_f32.to_radians().tan() * aspect).atan();
        let equivalent = fit(with_horizontal_fov(standard_horizontal)?)?;
        let narrow = fit(with_horizontal_fov(35_f32.to_radians())?)?;
        let wide_fov = 110_f32.to_radians();
        let wide = fit(with_horizontal_fov(wide_fov)?)?;
        for (index, cascade) in wide.iter().enumerate() {
            let standard_projection = standard[index].projection.iter().flatten();
            let equivalent_projection = equivalent[index].projection.iter().flatten();
            for (standard, equivalent) in standard_projection.zip(equivalent_projection) {
                assert!((standard - equivalent).abs() < 1e-5);
            }
            assert!(narrow[index].texel_size < standard[index].texel_size);
            assert!(standard[index].texel_size < cascade.texel_size);
            let projection = Mat4::from_cols_array_2d(&cascade.projection);
            for depth in [cascade.near, cascade.far] {
                let width = depth * (wide_fov * 0.5).tan();
                for x in [-width, width] {
                    for y in [-width / aspect, width / aspect] {
                        let clip = projection.transform_point3(eye + Vec3::new(x, y, -depth));
                        assert!(
                            clip.x.abs() <= 1.
                                && clip.y.abs() <= 1.
                                && (0. ..=1.).contains(&clip.z)
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn distant_terrain_retains_its_anchor_and_changes_span_in_five_metre_steps() {
        let mut shadow = TerrainShadowCamera::default();
        let light = [0.0, 0.6, 0.8];
        let matrix = shadow.projection(&scene_camera(0.0, 20.0), light).unwrap();
        assert_eq!(
            shadow.projection(&scene_camera(1.0, 20.0), light),
            Some(matrix)
        );
        assert!(shadow
            .projection(&scene_camera(2.0, 20.0), [0.0, 1.0, 0.0])
            .is_none());
        assert_eq!(shadow.anchor, Some(Vec3::ZERO));
        let matrix = shadow.projection(&scene_camera(1.25, 21.0), light).unwrap();
        assert_eq!(shadow.anchor, Some(Vec3::new(1.25, 0.0, 0.0)));
        let clip = Mat4::from_cols_array_2d(&matrix);
        assert!(clip.transform_point3(Vec3::new(1.25, 0.0, 0.0)).x.abs() < 1e-5);
        assert!(
            (clip.transform_point3(Vec3::new(23.75, 0.0, 0.0)).x - 1.0).abs() < 1e-5,
            "distance 21 m should fit a 45 m square"
        );
    }

    #[test]
    fn distant_terrain_depth_uses_raw_light_distance_and_wgpu_clip_planes() {
        let mut shadow = TerrainShadowCamera::default();
        let light = Vec3::new(0.0, 1.2, 1.6);
        for (distance, eye_offset, far) in [(20.0, 41.0, 200.0), (250.0, 101.0, 400.0)] {
            let matrix = shadow
                .projection(&scene_camera(0.0, distance), light.to_array())
                .unwrap();
            let clip = Mat4::from_cols_array_2d(&matrix);
            let eye = light * eye_offset;
            let backward = light.normalize();
            let center = clip.transform_point3(Vec3::ZERO);
            assert!(center.truncate().length() < 1e-5);
            assert!((center.z - (eye.length() - 1.0) / (far - 1.0)).abs() < 1e-5);
            assert!(clip.transform_point3(eye - backward).z.abs() < 1e-5);
            assert!((clip.transform_point3(eye - backward * far).z - 1.0).abs() < 1e-5);
        }
    }
}
