use anyhow::{ensure, Context, Result};
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};

use super::LampTile;

pub(super) const FOV_Y: f32 = 45. * std::f32::consts::PI / 180.;

/// How many chunks [`Instance::with_lamp_tile`] counts in a row of the world.
/// `lamp_tile_columns` of the scene shader is the same.
pub(super) const LAMP_TILE_COLUMNS: u32 = 1024;

/// How far beside the window of a mirror objects still throw shadows into it.
const SHADOW_REACH: f32 = 2.;

/// The smallest window of the picture with all the corners in it. None of them
/// may be in the picture, and one behind the eye takes all of it.
fn window(matrix: &Mat4, corners: impl Iterator<Item = Vec3>) -> Option<[[f32; 2]; 2]> {
    let [mut low, mut high] = [Vec2::INFINITY, Vec2::NEG_INFINITY];
    for corner in corners {
        let point = *matrix * corner.extend(1.);
        if point.w < 0.01 {
            return Some([[-1.; 2], [1.; 2]]);
        }
        let point = point.truncate().truncate() / point.w;
        low = low.min(point);
        high = high.max(point);
    }
    let [low, high] = [low.max(Vec2::NEG_ONE), high.min(Vec2::ONE)];
    (low.cmplt(high).all()).then(|| [low.to_array(), high.to_array()])
}

/// Six world-space clipping planes for a WGPU view-projection matrix.
#[derive(Clone)]
pub struct ViewFrustum {
    planes: [Vec4; 6],
}

impl ViewFrustum {
    /// Extracts normalized planes from a column-major zero-to-one clip matrix.
    pub fn from_projection(projection: [[f32; 4]; 4]) -> Option<Self> {
        let matrix = Mat4::from_cols_array_2d(&projection);
        let determinant = matrix.determinant();
        if !determinant.is_finite() || determinant == 0.0 {
            return None;
        }
        let rows = matrix.transpose();
        let [x, y, z, w] = [rows.x_axis, rows.y_axis, rows.z_axis, rows.w_axis];
        let mut planes = [w + x, w - x, w + y, w - y, z, w - z];
        for plane in &mut planes {
            *plane /= plane.truncate().length();
            if !plane.is_finite() {
                return None;
            }
        }
        Some(Self { planes })
    }

    /// Tests a world-space axis-aligned box, given its minimum and maximum corners.
    pub fn aabb_visible(&self, [min, max]: [[f32; 3]; 2]) -> bool {
        let min = Vec3::from_array(min);
        let max = Vec3::from_array(max);
        self.planes.iter().all(|plane| {
            let toward_inside = plane.truncate().cmpge(Vec3::ZERO);
            let positive_vertex = Vec3::select(toward_inside, max, min);
            plane.dot(positive_vertex.extend(1.0)) >= 0.0
        })
    }

    /// Tests a world-space bounding sphere against the six clipping planes.
    pub fn sphere_visible(&self, center: [f32; 3], radius: f32) -> bool {
        let point = Vec3::from_array(center).extend(1.);
        self.planes.iter().all(|plane| plane.dot(point) >= -radius)
    }
}

/// Distance curve and horizon color for fog on the terrain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainFog {
    parameters: [f32; 3],
    horizon: [f32; 3],
    /// Strength of the rain, snow or hail between the eye and the scene.
    falling: f32,
    underwater: [[f32; 4]; 2],
}

impl TerrainFog {
    /// Creates fog from near and far distances, a positive curve exponent, and RGB in 0–1.
    pub fn new([start, end, curve]: [f32; 3], horizon: [f32; 3]) -> Result<Self> {
        ensure!(
            [start, end, curve].into_iter().all(f32::is_finite)
                && start >= 0.
                && end > start
                && curve > 0.,
            "invalid terrain fog distances or curve"
        );
        ensure!(
            horizon.iter().all(|channel| (0.0..=1.0).contains(channel)),
            "invalid terrain fog horizon color"
        );
        Ok(Self {
            parameters: [start, end, curve],
            horizon,
            falling: 0.,
            underwater: [[0.; 4]; 2],
        })
    }

    /// Takes the weather's distances, horizon color and strength of what
    /// falls, and keeps the underwater tint. A horizon can be brighter than one.
    pub fn with_weather(
        mut self,
        parameters: [f32; 3],
        horizon: [f32; 3],
        falling: f32,
    ) -> Result<Self> {
        ensure!(
            horizon.iter().all(|channel| (0.0..=8.0).contains(channel))
                && falling.is_finite()
                && falling >= 0.,
            "invalid weather fog color or strength"
        );
        self.parameters = Self::new(parameters, [0.; 3])?.parameters;
        self.horizon = horizon;
        self.falling = falling;
        Ok(self)
    }

    /// Adds submerged-terrain fog below the given lot-local water surface height.
    /// The tint can be as bright as the horizon of the weather.
    pub fn with_underwater(
        mut self,
        surface_y: f32,
        depth_scale: f32,
        murk_scale: f32,
        tint: [f32; 3],
    ) -> Result<Self> {
        ensure!(
            surface_y.is_finite()
                && depth_scale.is_finite()
                && murk_scale.is_finite()
                && depth_scale >= 0.
                && murk_scale >= 0.,
            "invalid underwater terrain fog surface or scale"
        );
        ensure!(
            tint.iter().all(|channel| (0.0..=8.0).contains(channel)),
            "invalid underwater terrain fog tint"
        );
        let [r, g, b] = tint;
        self.underwater = [[surface_y, depth_scale, murk_scale, 1.], [r, g, b, 0.]];
        Ok(self)
    }

    /// Keeps the air fog above a known water surface when the water tint is unavailable.
    pub fn above_water_only(mut self, surface_y: f32) -> Result<Self> {
        ensure!(surface_y.is_finite(), "invalid terrain fog water surface");
        self.underwater = [[surface_y, 1., 0., -1.], [0.; 4]];
        Ok(self)
    }

    pub(super) fn uniforms(self) -> [[f32; 4]; 4] {
        let [start, end, curve] = self.parameters;
        let [r, g, b] = self.horizon;
        let [water_parameters, water_color] = self.underwater;
        [
            [start, end, curve, 1.],
            [r, g, b, self.falling],
            water_parameters,
            water_color,
        ]
    }
}

/// What the sky gives the water at the hour of the view, in the axes of the
/// scene. A view without one shows the water in its authored colors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterLight {
    /// The color of the sea itself.
    pub tint: [f32; 3],
    /// Horizon away from the sun and towards it.
    pub horizon: [[f32; 3]; 2],
    /// Toward the sun, below the horizon at night.
    pub toward_sun: [f32; 3],
    /// Toward the sun or the moon, whichever lights the world.
    pub toward_light: [f32; 3],
    /// The color of their reflection in a pool.
    pub glint: [f32; 3],
}

/// What stands in the sky before its colors. It shows with a world dome and an
/// uploaded material.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SkyBodies {
    /// Half the widths of the sun, its halo, the moon and its halo, in shares
    /// of their distance. The moon is opposite the sun. Zero hides one.
    pub sizes: [f32; 4],
    pub sun: [f32; 3],
    pub halo: [f32; 3],
    /// Which of the eight pictures the moon has.
    pub phase: u8,
    /// How bright the stars and the moon are.
    pub stars: f32,
    pub moon: f32,
    /// The turn of the dome with its stars round the axis Z of the world and
    /// then round X.
    pub turn: [f32; 2],
    /// The lower and the upper layer.
    pub clouds: Option<[SkyClouds; 2]>,
}

/// A layer of clouds over the scene.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SkyClouds {
    /// How far the noise has drifted, in repeats.
    pub offset: [f32; 2],
    /// The noise above which a cloud is, and how soft its edge is.
    pub threshold: f32,
    pub sharpness: f32,
    /// Away from the sun and towards it, the same two at the horizon, and the
    /// shadow in the cloud.
    pub tints: [[f32; 3]; 5],
}

impl SkyBodies {
    fn numbers(&self) -> impl Iterator<Item = f32> + '_ {
        let clouds = self.clouds.iter().flatten().flat_map(|layer| {
            let numbers = [layer.threshold, layer.sharpness];
            let tints = layer.tints.iter().flatten().copied();
            layer.offset.into_iter().chain(numbers).chain(tints)
        });
        (self.sizes.into_iter())
            .chain(self.sun)
            .chain(self.halo)
            .chain([self.stars, self.moon])
            .chain(self.turn)
            .chain(clouds)
    }
}

/// Authored directional colors for the clear sky.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyGradient {
    colors: [[f32; 3]; 4],
    toward_sun: [f32; 3],
    minimum_y: Option<f32>,
    world_dome: Option<([f32; 3], f32)>,
    bloom_weight: f32,
    bodies: Option<SkyBodies>,
}

impl WaterLight {
    /// Checks the colors and normalizes the directions.
    fn checked(mut self) -> Result<Self> {
        let colors = [self.tint, self.horizon[0], self.horizon[1], self.glint];
        ensure!(
            (colors.iter().flatten()).all(|channel| channel.is_finite() && *channel >= 0.),
            "invalid water color"
        );
        for direction in [&mut self.toward_sun, &mut self.toward_light] {
            *direction = Vec3::from_array(*direction)
                .try_normalize()
                .context("invalid water light direction")?
                .to_array();
        }
        Ok(self)
    }
}

impl SkyGradient {
    /// Creates a gradient in horizon dark, horizon light, sky dark, sky light order.
    pub fn new(colors: [[f32; 3]; 4], toward_sun: [f32; 3]) -> Result<Self> {
        ensure!(
            (colors.iter().flatten()).all(|value| value.is_finite() && *value >= 0.),
            "invalid sky gradient color"
        );
        let toward_sun = Vec3::from_array(toward_sun)
            .try_normalize()
            .context("invalid sun direction for the sky gradient")?
            .to_array();
        Ok(Self {
            colors,
            toward_sun,
            minimum_y: None,
            world_dome: None,
            bloom_weight: 0.0,
            bodies: None,
        })
    }

    /// Returns the four normalized source RGB values in gradient order.
    pub fn colors(self) -> [[f32; 3]; 4] {
        self.colors
    }

    /// Returns the direction used to blend the dark and light colors.
    pub fn toward_sun(self) -> [f32; 3] {
        self.toward_sun
    }

    /// Clips the stock sky at the given scene-local height on the far plane.
    pub fn with_minimum_y(mut self, minimum_y: f32) -> Result<Self> {
        ensure!(minimum_y.is_finite(), "invalid sky lower clip plane");
        self.minimum_y = Some(minimum_y);
        Ok(self)
    }

    pub(super) fn minimum_y(self) -> Option<f32> {
        self.minimum_y
    }

    /// Draws the sky cube round the camera, for a lot at the given place in the
    /// world. Its colors go by the direction from the middle of the world.
    pub fn with_world_dome(mut self, origin: [f32; 3], heading: f32) -> Result<Self> {
        ensure!(
            origin.into_iter().all(f32::is_finite) && heading.is_finite(),
            "invalid sky dome coordinate frame"
        );
        self.world_dome = Some((origin, heading));
        Ok(self)
    }

    /// Returns the lot's world origin and lot-to-world yaw for the sky cube.
    pub fn world_dome(self) -> Option<([f32; 3], f32)> {
        self.world_dome
    }

    /// Sets the alpha written by the sky into the scene's bloom source.
    pub fn with_bloom_weight(mut self, weight: f32) -> Result<Self> {
        ensure!((0.0..=1.0).contains(&weight), "invalid sky bloom weight");
        self.bloom_weight = weight;
        Ok(self)
    }

    pub(super) fn bloom_weight(self) -> f32 {
        self.bloom_weight
    }

    /// Puts the sun, the moon, the stars and the clouds into the dome.
    pub fn with_bodies(mut self, bodies: SkyBodies) -> Result<Self> {
        ensure!(
            bodies.numbers().all(f32::is_finite) && bodies.phase < 8,
            "invalid bodies in the sky"
        );
        self.bodies = Some(bodies);
        Ok(self)
    }

    /// What stands in the sky of a dome.
    pub fn bodies(self) -> Option<SkyBodies> {
        self.bodies.filter(|_| self.world_dome.is_some())
    }
}

/// Per-channel coefficients of the installed scene's presentation transfer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GammaCurve([f32; 3]);

impl GammaCurve {
    /// Creates a curve with finite, positive RGB coefficients.
    pub fn new(channels: [f32; 3]) -> Result<Self> {
        ensure!(
            channels
                .into_iter()
                .all(|value| value.is_finite() && value >= f32::MIN_POSITIVE),
            "invalid GammaBlit coefficients"
        );
        Ok(Self(channels))
    }

    /// Returns the coefficients in RGB order.
    pub fn channels(self) -> [f32; 3] {
        self.0
    }
}

/// World-space camera and its clip planes in wgpu's zero-to-one depth range.
#[derive(Clone)]
pub struct CameraView {
    eye: [f32; 3],
    target: [f32; 3],
    pub(super) matrix: [[f32; 4]; 4],
    pub(super) view_axes: [Vec3; 2],
    pub(super) direction: Vec3,
    pub(super) aspect: f32,
    pub(super) fov_y: f32,
    pub(super) depths: [f32; 2],
    frustum: Option<ViewFrustum>,
    terrain_fog: Option<TerrainFog>,
    sky_gradient: Option<SkyGradient>,
    /// Nothing but black lies behind the scene, and the sky only lights it.
    pub(super) black_backdrop: bool,
    gamma_curve: Option<GammaCurve>,
    bloom_high_resolution: Option<bool>,
    sun_color: Option<[f32; 3]>,
    pub(super) water_light: Option<WaterLight>,
    pub(super) probe_light: [f32; 3],
    pub(super) fallback_sun: f32,
    pub(super) lot_tint: [f32; 4],
    pub(super) black_light: [[f32; 4]; 2],
    pub(super) bloom_ramp: [f32; 2],
    pub(super) area_fog: bool,
    /// The picture feeds another view, which applies the curve and the bloom.
    pub(super) for_mirror: bool,
    /// The only part of the picture that is needed, as low and high x and y of
    /// the clip space, or all of it.
    pub(super) window: Option<[[f32; 2]; 2]>,
    pub(super) night_glow: f32,
}

impl CameraView {
    /// Builds a perspective view with a 45-degree vertical angle and Y up.
    pub fn look_at(eye: [f32; 3], target: [f32; 3], aspect: f32, depths: [f32; 2]) -> Result<Self> {
        let (eye, target) = Self::validate_framing(eye, target, aspect, depths)?;
        let [near, far] = depths;
        Ok(Self::perspective(eye, target, aspect, near, far))
    }

    /// Builds a perspective view with the given horizontal angle in radians.
    pub fn look_at_with_horizontal_fov(
        eye: [f32; 3],
        target: [f32; 3],
        aspect: f32,
        depths: [f32; 2],
        horizontal_fov_radians: f32,
    ) -> Result<Self> {
        let (eye, target) = Self::validate_framing(eye, target, aspect, depths)?;
        ensure!(
            horizontal_fov_radians > 0.0 && horizontal_fov_radians < std::f32::consts::PI,
            "invalid horizontal field of view"
        );
        let fov_y = 2.0 * ((horizontal_fov_radians * 0.5).tan() / aspect).atan();
        ensure!(
            fov_y > 0.0 && fov_y < std::f32::consts::PI,
            "invalid vertical field of view after aspect conversion"
        );
        let view = Self::perspective_with_fov(eye, target, aspect, depths, fov_y);
        ensure!(view.frustum.is_some(), "invalid camera projection");
        Ok(view)
    }

    fn validate_framing(
        eye: [f32; 3],
        target: [f32; 3],
        aspect: f32,
        [near, far]: [f32; 2],
    ) -> Result<(Vec3, Vec3)> {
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
        Ok((eye, target))
    }

    pub(super) fn perspective(eye: Vec3, target: Vec3, aspect: f32, near: f32, far: f32) -> Self {
        Self::perspective_with_fov(eye, target, aspect, [near, far], FOV_Y)
    }

    fn perspective_with_fov(
        eye: Vec3,
        target: Vec3,
        aspect: f32,
        [near, far]: [f32; 2],
        fov_y: f32,
    ) -> Self {
        let direction = (target - eye).normalize();
        let up = if direction.y.abs() > 0.999 {
            Vec3::Z
        } else {
            Vec3::Y
        };
        let matrix =
            Mat4::perspective_rh(fov_y, aspect, near, far) * Mat4::look_at_rh(eye, target, up);
        Self::from_projection(eye, target, direction, aspect, fov_y, [near, far], matrix)
    }

    pub(super) fn cube_faces(eye: Vec3, world_yaw: f32, [near, far]: [f32; 2]) -> [Self; 6] {
        // Viewed from inside, WebGPU cube faces use a left-handed camera.
        // In DDS face order, the vertical faces have their own up axes.
        let world_to_local = Quat::from_rotation_y(-world_yaw);
        let fov_y = std::f32::consts::FRAC_PI_2;
        let projection = Mat4::perspective_lh(fov_y, 1.0, near, far);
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
            Self::from_projection(eye, eye + forward, forward, 1.0, fov_y, [near, far], matrix)
        })
    }

    fn from_projection(
        eye: Vec3,
        target: Vec3,
        direction: Vec3,
        aspect: f32,
        fov_y: f32,
        depths: [f32; 2],
        matrix: Mat4,
    ) -> Self {
        let rows = matrix.transpose();
        let matrix = matrix.to_cols_array_2d();
        Self {
            eye: eye.to_array(),
            target: target.to_array(),
            matrix,
            view_axes: [rows.x_axis.truncate(), rows.y_axis.truncate()],
            direction,
            aspect,
            fov_y,
            depths,
            frustum: ViewFrustum::from_projection(matrix),
            terrain_fog: None,
            sky_gradient: None,
            black_backdrop: false,
            gamma_curve: None,
            bloom_high_resolution: None,
            sun_color: None,
            water_light: None,
            probe_light: [1., 0., 0.],
            fallback_sun: 1.,
            lot_tint: [1., 1., 1., 0.],
            black_light: [[0.; 4]; 2],
            bloom_ramp: [-1.; 2],
            area_fog: false,
            for_mirror: false,
            window: None,
            night_glow: 0.,
        }
    }

    /// What the reflecting side of a flat mirror shows this camera. The plane
    /// is an inward one, so the camera has to lie on its positive side. The
    /// picture has its sides swapped, which keeps the winding of triangles, and
    /// starts at the mirror: nothing from behind it gets in. Only what shows
    /// between the `corners` of the glass is needed, and culling leaves out what
    /// lies more than `reach` in front of the reflected eye.
    pub(super) fn mirrored(
        &self,
        plane: [f32; 4],
        corners: impl Iterator<Item = Vec3>,
        reach: f32,
    ) -> Option<Self> {
        let plane = Vec4::from_array(plane);
        let normal = plane.truncate();
        let reflect = |v: Vec3, w: f32| v - 2. * (normal.dot(v) + plane.w * w) * normal;
        let flip = Mat4::from_cols(
            reflect(Vec3::X, 0.).extend(0.),
            reflect(Vec3::Y, 0.).extend(0.),
            reflect(Vec3::Z, 0.).extend(0.),
            reflect(Vec3::ZERO, 1.).extend(1.),
        );
        let matrix = Mat4::from_scale(Vec3::new(-1., 1., 1.))
            * Mat4::from_cols_array_2d(&self.matrix)
            * flip;
        // The glass itself and its frame lie in the plane, so start past them.
        let start = plane - Vec4::W * 0.002;
        // Depth grows from the mirror and stays within the old far corners.
        let back = matrix.inverse();
        let steepest = [[-1., -1.], [1., -1.], [-1., 1.], [1., 1.]]
            .into_iter()
            .filter_map(|[x, y]| {
                let corner = back * Vec4::new(x, y, 1., 1.);
                let height = start.dot(corner);
                (height > 0.).then_some(1. / height)
            })
            .reduce(f32::min)?;
        let mut rows = matrix.transpose();
        rows.z_axis = start * steepest;
        let matrix = rows.transpose();
        let direction = reflect(self.direction, 0.);
        let eye = reflect(self.eye.into(), 1.);
        let window = window(&matrix, corners)?;
        // What stands beside the window still throws its shadow into it.
        let side = |plane: Vec4| {
            let plane = plane / plane.truncate().length();
            plane + Vec4::W * SHADOW_REACH
        };
        let [x, y, w] = [rows.x_axis, rows.y_axis, rows.w_axis];
        let planes = [
            side(x - window[0][0] * w),
            side(window[1][0] * w - x),
            side(y - window[0][1] * w),
            side(window[1][1] * w - y),
            start,
            (-direction).extend(direction.dot(eye) + reach),
        ];
        let matrix = matrix.to_cols_array_2d();
        Some(Self {
            eye: eye.to_array(),
            target: reflect(self.target.into(), 1.).to_array(),
            matrix,
            view_axes: [rows.x_axis.truncate(), rows.y_axis.truncate()],
            direction,
            frustum: (planes.iter().all(|plane| plane.is_finite()))
                .then_some(ViewFrustum { planes }),
            for_mirror: true,
            window: Some(window),
            ..self.clone()
        })
    }

    /// The pixels of a picture that are needed: left, top, width and height.
    pub(super) fn needed_pixels(&self, size: [u32; 2]) -> Option<[u32; 4]> {
        let [low, high] = self.window?;
        let [left, right] = [low[0], high[0]].map(|x| (x + 1.) / 2. * size[0] as f32);
        let [top, bottom] = [high[1], low[1]].map(|y| (1. - y) / 2. * size[1] as f32);
        let [left, top] = [left, top].map(|edge| edge.floor().max(0.) as u32);
        let right = (right.ceil() as u32).min(size[0]);
        let bottom = (bottom.ceil() as u32).min(size[1]);
        Some([left, top, right - left, bottom - top])
    }

    /// Supply an explicit camera up axis, including roll at the poles.
    /// Apply projection offsets after setting this axis.
    pub fn with_up_axis(mut self, up: [f32; 3]) -> Result<Self> {
        let up = Vec3::from_array(up);
        ensure!(
            self.direction.cross(up).try_normalize().is_some(),
            "invalid camera up axis"
        );
        let [near, far] = self.depths;
        let matrix = Mat4::perspective_rh(self.fov_y, self.aspect, near, far)
            * Mat4::look_to_rh(Vec3::from_array(self.eye), self.direction, up);
        let rows = matrix.transpose();
        self.view_axes = [rows.x_axis.truncate(), rows.y_axis.truncate()];
        self.matrix = matrix.to_cols_array_2d();
        self.frustum = ViewFrustum::from_projection(self.matrix);
        ensure!(self.frustum.is_some(), "invalid oriented camera projection");
        Ok(self)
    }

    /// Moves the perspective window right and up at unit depth. The scene
    /// moves in the opposite direction. The eye, focus and pose axes stay put.
    pub fn with_projection_offset(mut self, offset: [f32; 2]) -> Result<Self> {
        if offset == [0.; 2] {
            return Ok(self);
        }
        let height = 2. * (self.fov_y * 0.5).tan();
        let extent = [height * self.aspect, height];
        let shift: [f32; 2] = std::array::from_fn(|i| {
            let low = offset[i] - 0.5 * extent[i];
            let high = low + extent[i];
            (high + low) / (high - low)
        });
        // Subtract the optical centre from clip XY before division by W.
        for column in &mut self.matrix {
            column[0] -= shift[0] * column[3];
            column[1] -= shift[1] * column[3];
        }
        self.frustum = ViewFrustum::from_projection(self.matrix);
        ensure!(self.frustum.is_some(), "invalid camera projection offset");
        Ok(self)
    }

    /// Enables terrain fog in the main color pass for this camera.
    pub fn with_terrain_fog(mut self, fog: TerrainFog) -> Self {
        self.terrain_fog = Some(fog);
        self
    }

    /// Returns the fog settings carried by this camera.
    pub fn terrain_fog(&self) -> Option<TerrainFog> {
        self.terrain_fog
    }

    /// Lets the weather dim everything outdoors, not only the ground.
    pub fn with_weather_fog(
        mut self,
        parameters: [f32; 3],
        horizon: [f32; 3],
        falling: f32,
    ) -> Result<Self> {
        let base = match self.terrain_fog {
            Some(fog) => fog,
            None => TerrainFog::new(parameters, [0.; 3])?,
        };
        self.terrain_fog = Some(base.with_weather(parameters, horizon, falling)?);
        self.area_fog = true;
        Ok(self)
    }

    /// Interpolate only the air fog distances, retaining any underwater
    /// tint and sky profile. A clear camera starts at its far clip plane.
    pub fn with_area_fog(mut self, planes: [f32; 2], weight: f32) -> Self {
        if weight <= 0.
            || planes[0] < 0.
            || planes[1] <= planes[0]
            || !planes.iter().all(|v| v.is_finite())
            || !weight.is_finite()
        {
            return self;
        }
        let horizon = self
            .sky_gradient
            .map_or_else(|| self.sun_color(), |sky| sky.colors[0]);
        let mut fog = self.terrain_fog.unwrap_or(TerrainFog {
            parameters: [self.depths[1], self.depths[1] + planes[1], 1.],
            horizon: horizon.map(|c| c.clamp(0., 1.)),
            falling: 0.,
            underwater: [[0.; 4]; 2],
        });
        let t = weight.min(1.);
        for (distance, target) in fog.parameters.iter_mut().zip(planes) {
            *distance = (1. - t) * *distance + t * target;
        }
        if fog.parameters[1] > fog.parameters[0] {
            self.terrain_fog = Some(fog);
            self.area_fog = true;
        }
        self
    }

    /// Sets the ambient scale after filtering the diffuse probe. The
    /// unprobed lighting path has a white sun, independent of sky color.
    /// The bloom ramp is threshold and gain, disabled for negative values.
    pub fn with_light_profile(mut self, ambient: f32, sun: f32, bloom_ramp: [f32; 2]) -> Self {
        if ambient.is_finite() && ambient >= 0. {
            self.probe_light[0] = ambient;
        }
        if sun.is_finite() && sun >= 0. {
            self.fallback_sun = sun;
        }
        self.bloom_ramp = bloom_ramp;
        self
    }

    /// Limits the lot highlight to the current parcel in lot-local space.
    pub fn with_lot_tint(mut self, extent: [f32; 2], color: [f32; 3]) -> Self {
        self.probe_light[1..].copy_from_slice(&extent);
        let [r, g, b] = color;
        self.lot_tint = [r, g, b, f32::from(u8::from(color != [1.; 3]))];
        self
    }

    /// Installed room-effect response and emission coefficients.
    pub fn with_black_light(mut self, coefficients: [[f32; 4]; 2]) -> Self {
        if coefficients.iter().flatten().all(|v| v.is_finite()) {
            self.black_light = coefficients;
        }
        self
    }

    /// Enables the authored sky background for this camera.
    pub fn with_sky_gradient(mut self, gradient: SkyGradient) -> Self {
        self.sky_gradient = Some(gradient);
        self
    }

    /// Draws black behind the scene, as under the ground. The sky keeps its light.
    pub fn with_black_backdrop(mut self) -> Self {
        self.black_backdrop = true;
        self
    }

    /// Returns the sky gradient carried by this camera.
    pub fn sky_gradient(&self) -> Option<SkyGradient> {
        self.sky_gradient
    }

    /// Uses raw scene color followed by the supplied presentation transfer.
    pub fn with_gamma_curve(mut self, curve: GammaCurve) -> Self {
        self.gamma_curve = Some(curve);
        self
    }

    /// Returns the optional scene presentation transfer for this view.
    pub fn gamma_curve(&self) -> Option<GammaCurve> {
        self.gamma_curve
    }

    /// Runs the scene bloom before the presentation transfer for this view.
    /// Requires a gamma curve. High resolution doubles the second scratch target.
    pub fn with_bloom(mut self, high_resolution: bool) -> Self {
        self.bloom_high_resolution = Some(high_resolution);
        self
    }

    /// How much street lamps and the windows of far houses glow, up to one.
    pub fn with_night_glow(mut self, glow: f32) -> Self {
        self.night_glow = glow.clamp(0., 1.);
        self
    }

    /// Sets the linear RGB of the directional light used with the exterior diffuse probe.
    pub fn with_sun_color(mut self, color: [f32; 3]) -> Self {
        self.sun_color = Some(color);
        self
    }

    /// Shows all water in the light of the hour.
    pub fn with_water_light(mut self, light: WaterLight) -> Result<Self> {
        self.water_light = Some(light.checked()?);
        Ok(self)
    }

    /// Returns the directional light color, white unless the view supplies one.
    pub fn sun_color(&self) -> [f32; 3] {
        self.sun_color.unwrap_or([1.; 3])
    }

    pub(super) fn bloom_high_resolution(&self) -> Option<bool> {
        self.gamma_curve.and(self.bloom_high_resolution)
    }

    /// Returns the position used to measure distance and select detail.
    pub fn eye(&self) -> [f32; 3] {
        self.eye
    }

    /// Returns the world-space focus point of the view.
    pub fn target(&self) -> [f32; 3] {
        self.target
    }

    /// Returns the camera's normalized world-space forward direction.
    pub fn direction(&self) -> [f32; 3] {
        self.direction.to_array()
    }

    /// Tests a world-space axis-aligned box, given its minimum and maximum corners.
    pub fn aabb_visible(&self, bounds: [[f32; 3]; 2]) -> bool {
        self.frustum
            .as_ref()
            .is_some_and(|frustum| frustum.aabb_visible(bounds))
    }

    /// Tests a world-space bounding sphere against the six view planes.
    pub fn sphere_visible(&self, center: [f32; 3], radius: f32) -> bool {
        self.frustum
            .as_ref()
            .is_some_and(|frustum| frustum.sphere_visible(center, radius))
    }

    /// Maps this view's inward unit planes into the parent world, given
    /// the view frame's world origin and rotation about positive Y.
    pub fn world_planes(&self, origin: [f32; 3], yaw: f32) -> Option<[[f32; 4]; 6]> {
        let origin = Vec3::from_array(origin);
        if !origin.is_finite() || !yaw.is_finite() {
            return None;
        }
        let rotation = Quat::from_rotation_y(yaw);
        let planes = self.frustum.as_ref()?.planes.map(|plane| {
            let normal = rotation * plane.truncate();
            normal.extend(plane.w - normal.dot(origin)).to_array()
        });
        planes
            .iter()
            .flatten()
            .all(|v| v.is_finite())
            .then_some(planes)
    }
}

/// GPU instance data for scene objects and depth-only meteor casters.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Instance {
    pub(super) transform: InstanceTransform,
    pub(super) billboard: BillboardInstance,
    has_billboard_frames: u32,
    jet: [f32; 6],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct InstanceTransform {
    position_scale: [f32; 4],
    sin_cos: [f32; 2],
    /// Room light (W = 1) or the first column of a meteor basis (W = -1).
    /// A caster has no lighting stage, so its remaining columns also fit this stream.
    interior_light: [f32; 4],
    interior_direct: [f32; 3],
    interior_direction: [f32; 3],
    /// Surfaces are cut below this height. `f32::MIN` cuts nothing, and so do
    /// the heights that number the layers of rugs: see `with_rug_layer`.
    pub(super) waterline: f32,
    /// Quaternion (x, y, z, w) applied before the yaw. The identity
    /// keeps an upright model's vertices exactly as without it.
    tilt: [f32; 4],
    /// Scales the share of the parts that mix with the scene. The solid
    /// parts take it from the blend state.
    pub(super) opacity: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct BillboardInstance {
    primary_uv: [f32; 4],
    secondary_uv: [f32; 4],
    blend_and_depth: [f32; 2],
}

/// One layer of rugs in `waterline`, far below any world. The shader has the
/// same number.
const RUG_LAYER: f32 = -1e6;

/// A saved order is a u16. More layers than this would only lift a rug far off
/// its floor.
const MOST_RUG_LAYERS: u16 = 64;

impl Instance {
    /// Draws the rugs of the model above this many others, each of them one
    /// step nearer.
    pub fn with_rug_layer(mut self, under: u16) -> Self {
        self.transform.waterline = match under.min(MOST_RUG_LAYERS) {
            0 => f32::MIN,
            under => RUG_LAYER * f32::from(under),
        };
        self
    }

    pub(super) fn position(&self) -> Vec3 {
        let [x, y, z, _] = self.transform.position_scale;
        Vec3::new(x, y, z)
    }

    pub(super) const IDENTITY: Self = Self {
        transform: InstanceTransform {
            position_scale: [0., 0., 0., 1.],
            sin_cos: [0., 1.],
            interior_light: [0.; 4],
            interior_direct: [0.; 3],
            interior_direction: [0.; 3],
            waterline: f32::MIN,
            tilt: [0., 0., 0., 1.],
            opacity: 1.,
        },
        billboard: BillboardInstance {
            primary_uv: [0., 0., 1., 1.],
            secondary_uv: [0., 0., 1., 1.],
            blend_and_depth: [0., 0.3],
        },
        has_billboard_frames: 0,
        jet: [0.; 6],
    };

    /// Builds a transform around the model's authored origin.
    pub fn new([x, y, z]: [f32; 3], scale: f32, yaw: f32) -> Self {
        let (sin, cos) = yaw.sin_cos();
        Self {
            transform: InstanceTransform {
                position_scale: [x, y, z, scale],
                sin_cos: [sin, cos],
                ..Self::IDENTITY.transform
            },
            ..Self::IDENTITY
        }
    }

    /// Rotates the model by a quaternion (x, y, z, w) before its yaw, for an
    /// object that does not stand upright. One shorter than a unit also squeezes
    /// the model, as in the original. A meteor keeps its basis.
    pub fn with_tilt(mut self, tilt: [f32; 4]) -> Self {
        if !self.is_meteor_shadow() {
            self.transform.tilt = tilt;
        }
        self
    }

    /// Stretch an upright mesh along Y without widening it. The transform
    /// stores a common scale and the two coefficients of its horizontal
    /// rotation. Compensate both coefficients to keep X/Z unchanged.
    pub fn with_vertical_scale(mut self, factor: f32) -> Self {
        if factor.is_finite() && factor > 0. && !self.is_meteor_shadow() {
            self.transform.position_scale[3] *= factor;
            for coefficient in &mut self.transform.sin_cos {
                *coefficient /= factor;
            }
        }
        self
    }

    /// A rotating depth-only caster. The basis is already in the receiving scene's axes.
    pub fn meteor_shadow(position: [f32; 3], scale: f32, [x, y, z]: [[f32; 3]; 3]) -> Self {
        let mut instance = Self::new(position, scale, 0.);
        instance.transform.interior_light = [x[0], x[1], x[2], -1.];
        instance.transform.interior_direct = y;
        instance.transform.interior_direction = z;
        instance
    }

    /// Whether the lighting attributes instead hold the meteor's rotation basis.
    pub fn is_meteor_shadow(&self) -> bool {
        self.transform.interior_light[3] < 0.
    }

    /// Outdoor instances use their spare room-light attributes for tint,
    /// snow, leaf loss and foliage color. Indoor instances keep their
    /// directional rig and apply the highlight to the ambient component.
    pub fn with_weather(mut self, highlight: [f32; 3], weights: [f32; 3]) -> Self {
        if self.is_meteor_shadow() {
            return self;
        }
        if self.transform.interior_light[3] == 0. {
            self.transform.interior_light[..3].copy_from_slice(&highlight);
            self.transform.interior_direct = weights.map(|v| v.clamp(0., 1.));
        } else {
            for (channel, add) in self.transform.interior_light.iter_mut().zip(highlight) {
                *channel += add;
            }
        }
        self
    }

    /// Lights the instance as an object inside a room: the minimum-level object shader
    /// then multiplies the diffuse color by this room light instead of exterior light.
    pub fn with_interior_light(self, ambient: [f32; 3]) -> Self {
        self.with_object_light(ambient, [0.; 3], [0.; 3])
    }

    /// Assigns the object's minimum-level Phong light in the lot's coordinate frame.
    pub fn with_object_light(
        mut self,
        [r, g, b]: [f32; 3],
        direct: [f32; 3],
        direction: [f32; 3],
    ) -> Self {
        self.transform.interior_light = [r, g, b, 1.];
        self.transform.interior_direct = direct;
        self.transform.interior_direction = direction;
        self
    }

    /// Lights an instance outdoors with `count` lamps from `first` on in the list
    /// of [`SceneRenderer::set_object_lamps`](super::SceneRenderer::set_object_lamps).
    pub fn with_lamps(mut self, [first, count]: [u32; 2]) -> Self {
        if self.transform.interior_light[3] == 0. {
            self.transform.interior_direction = [first as f32, count as f32, 0.];
        }
        self
    }

    /// Lights a billboard outdoors at night by the light map of a chunk, which the
    /// instance buffer needs: see
    /// [`InstanceBuffer::set_lamp_map`](super::InstanceBuffer::set_lamp_map).
    pub fn with_lamp_tile(mut self, tile: LampTile) -> Self {
        if self.transform.interior_light[3] == 0. {
            // A negative count of lamps marks the chunk.
            let chunk = 1 + tile.chunk[0] + tile.chunk[1] * LAMP_TILE_COLUMNS;
            self.transform.interior_direction = [tile.layer as f32, -(chunk as f32), 0.];
        }
        self
    }

    /// Returns the room light assigned by [`Self::with_interior_light`].
    pub fn interior_light(&self) -> Option<[f32; 3]> {
        let [r, g, b, flag] = self.transform.interior_light;
        (flag > 0.).then_some([r, g, b])
    }

    /// Remaps a billboard's unit UVs to two rectangles of one authored atlas.
    ///
    /// Rectangles use [u_min, v_min, u_max, v_max]. Color uses the secondary
    /// weight, and depth uses the primary rectangle and its alpha threshold.
    pub fn with_billboard_frames(
        mut self,
        primary: [f32; 4],
        secondary: [f32; 4],
        secondary_weight: f32,
        depth_alpha_threshold: f32,
    ) -> Self {
        self.billboard = BillboardInstance {
            primary_uv: primary,
            secondary_uv: secondary,
            blend_and_depth: [secondary_weight, depth_alpha_threshold],
        };
        self.has_billboard_frames = 1;
        self
    }

    /// Returns whether authored atlas coordinates were assigned to this instance.
    pub fn uses_billboard_frames(&self) -> bool {
        self.has_billboard_frames != 0
    }

    /// Assign the material clock and optional stretch transition. These
    /// attributes are uploaded only for batches that contain a jet pass.
    pub fn with_particle_jet(mut self, seconds: f32, rate: Option<[f32; 4]>) -> Self {
        self.jet[..4].copy_from_slice(&rate.unwrap_or_default());
        self.jet[4] = seconds;
        self.jet[5] = f32::from(u8::from(rate.is_some()));
        self
    }

    pub(super) fn jet_data(&self) -> [[f32; 4]; 3] {
        let [sin, cos] = self.transform.sin_cos;
        let [source, start, target, end, now, enabled] = self.jet;
        [
            self.transform.position_scale,
            [sin, cos, now, enabled],
            [source, start, target, end],
        ]
    }

    pub(super) fn transform_radius(&self, radius: f32) -> f32 {
        let [sin, cos] = self.transform.sin_cos;
        let horizontal = sin * sin + cos * cos;
        let stretch = if horizontal > 1.00001 {
            horizontal.sqrt()
        } else {
            1.
        };
        self.transform.position_scale[3].abs() * stretch * radius
    }

    /// Applies the same transform used by the vertex shader.
    pub fn transform_point(&self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        let [sin, cos] = self.transform.sin_cos;
        let [dx, dy, dz, scale] = self.transform.position_scale;
        if self.is_meteor_shadow() {
            return std::array::from_fn(|i| {
                self.transform.position_scale[i]
                    + scale
                        * (x * self.transform.interior_light[i]
                            + y * self.transform.interior_direct[i]
                            + z * self.transform.interior_direction[i])
            });
        }
        let [x, y, z] = tilt_vector(self.transform.tilt, [x, y, z]);
        [
            dx + scale * (cos * x + sin * z),
            dy + scale * y,
            dz + scale * (cos * z - sin * x),
        ]
    }
}

/// The shader's quaternion rotation, in the same operation order.
fn tilt_vector([qx, qy, qz, w]: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let cross = |[ax, ay, az]: [f32; 3], [bx, by, bz]: [f32; 3]| {
        [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
    };
    let q = [qx, qy, qz];
    let t = cross(q, v).map(|c| 2. * c);
    let u = cross(q, t);
    std::array::from_fn(|i| v[i] + w * t[i] + u[i])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_post_height_preserves_footprint_and_conservative_bounds() {
        let base = Instance::new([3., 1., 4.], 1., 0.7);
        for factor in [0.25, 2.] {
            let post = base.with_vertical_scale(factor);
            let [x, _, z] = base.transform_point([1., 3., -2.]);
            let [px, py, pz] = post.transform_point([1., 3., -2.]);
            assert!((x - px).abs() < 1e-5 && (z - pz).abs() < 1e-5);
            assert!((py - 1. - 3. * factor).abs() < 1e-5);
            assert!((post.transform_radius(1.) - factor.max(1.)).abs() < 1e-5);
        }
    }

    #[test]
    fn projection_offset_preserves_pose_and_depth_and_shifts_the_frustum() -> Result<()> {
        let camera = CameraView::look_at_with_horizontal_fov(
            [0.; 3],
            [0., 0., -10.],
            2.,
            [0.25, 30.],
            std::f32::consts::FRAC_PI_2,
        )?;
        let matrix = camera.matrix;
        let camera = camera.with_projection_offset([0.; 2])?;
        assert_eq!(camera.matrix, matrix);
        assert!(!camera.sphere_visible([11., 0., -10.], 0.));
        let camera = camera.with_projection_offset([0.25, -0.125])?;
        assert_eq!(camera.eye(), [0.; 3]);
        assert_eq!(camera.target(), [0., 0., -10.]);
        assert!(camera.sphere_visible([11., 0., -10.], 0.));
        assert!(!camera.sphere_visible([-9., 0., -10.], 0.));
        for depth in [1., 10.] {
            let point = Vec4::new(0., 0., -depth, 1.);
            let before = Mat4::from_cols_array_2d(&matrix) * point;
            let after = Mat4::from_cols_array_2d(&camera.matrix) * point;
            assert_eq!([after.z, after.w], [before.z, before.w]);
            assert!((after.x / after.w + 0.25).abs() < 1e-6);
            assert!((after.y / after.w - 0.25).abs() < 1e-6);
        }
        assert!(camera.with_projection_offset([f32::NAN, 0.]).is_err());
        Ok(())
    }

    #[test]
    fn a_mirrored_view_swaps_the_sides_and_starts_at_the_glass() -> Result<()> {
        let camera = CameraView::look_at([1., 2., 4.], [0.5, 1., 0.], 1.5, [0.1, 50.])?;
        let corners = [Vec3::new(-9., -9., 0.), Vec3::new(9., 9., 0.)];
        let view = camera
            .mirrored([0., 0., 1., 0.], corners.into_iter(), 60.)
            .context("no view")?;
        assert_eq!(view.eye(), [1., 2., -4.]);
        let clip = |view: &CameraView, point: Vec3| {
            Mat4::from_cols_array_2d(&view.matrix) * point.extend(1.)
        };
        // A point of the glass is seen in the same place, with the sides swapped.
        let glass = Vec3::new(-0.4, 1.2, 0.);
        let [before, after] = [&camera, &view].map(|view| {
            let point = clip(view, glass);
            point / point.w
        });
        assert!((before.x + after.x).abs() < 1e-5 && (before.y - after.y).abs() < 1e-5);
        for (depth, inside) in [(-1., false), (0., false), (0.01, true), (40., true)] {
            let point = clip(&view, Vec3::new(1., 2., depth));
            assert_eq!(point.z >= 0. && point.z <= point.w, inside, "{depth}");
        }
        assert!(view.sphere_visible([1., 2., 9.], 0.));
        assert!(!view.sphere_visible([1., 2., -1.], 0.5));
        Ok(())
    }

    #[test]
    fn a_mirrored_view_needs_only_what_shows_in_its_glass() -> Result<()> {
        let camera = CameraView::look_at([0., 0., 4.], [0.; 3], 1., [0.1, 50.])?;
        // At the glass the picture is 3.31 metres wide.
        let glass = |x: f32| {
            let corners = [[0.; 2], [1.; 2]].map(|[u, v]| Vec3::new(x + u, v, 0.));
            camera.mirrored([0., 0., 1., 0.], corners.into_iter(), 20.)
        };
        let view = glass(0.).context("no view")?;
        // The sides of the picture are swapped, and its rows go down.
        assert_eq!(view.needed_pixels([100, 50]), Some([19, 9, 31, 16]));
        assert_eq!(camera.needed_pixels([100, 50]), None);
        // Behind the camera the window is 2.5 metres wide, and shadows reach
        // two metres into it.
        assert!(view.sphere_visible([1., 1., 6.], 0.));
        assert!(view.sphere_visible([-1., 1., 6.], 0.));
        assert!(!view.sphere_visible([-3., 1., 6.], 0.));
        assert!(!view.sphere_visible([6., 1., 6.], 0.));
        // The reach counts from the reflected eye four metres behind the glass.
        assert!(view.sphere_visible([2., 2., 15.], 0.));
        assert!(!view.sphere_visible([2., 2., 17.], 0.));
        assert!(glass(3.).is_none(), "the glass is beside the picture");
        // Glass that passes the eye may show anywhere.
        let past = [Vec3::new(1., 0., -1.), Vec3::new(1., 0., 9.)];
        let view = camera.mirrored([-1., 0., 0., 1.], past.into_iter(), 20.);
        let view = view.context("no view")?;
        assert_eq!(view.needed_pixels([100, 50]), Some([0, 0, 100, 50]));
        Ok(())
    }

    #[test]
    fn seasonal_attributes_share_the_instance_stream_without_overwriting_indoor_lights() {
        let outdoor = Instance::IDENTITY.with_weather([0.25; 3], [2., -1., 0.75]);
        assert_eq!(outdoor.interior_light(), None);
        assert_eq!(outdoor.transform.interior_light, [0.25, 0.25, 0.25, 0.]);
        assert_eq!(outdoor.transform.interior_direct, [1., 0., 0.75]);
        let indoor = Instance::IDENTITY
            .with_object_light([0.25; 3], [0.5; 3], [0., 1., 0.])
            .with_weather([0.25; 3], [1.; 3]);
        assert_eq!(indoor.interior_light(), Some([0.5; 3]));
        assert_eq!(indoor.transform.interior_direct, [0.5; 3]);
        assert_eq!(indoor.transform.interior_direction, [0., 1., 0.]);
    }

    #[test]
    fn a_tilt_rotates_the_model_before_its_yaw_and_leaves_upright_models_alone() {
        let upright = Instance::new([1., 2., 3.], 2., 0.7);
        assert_eq!(
            upright.with_tilt(Quat::IDENTITY.to_array()).transform,
            upright.transform
        );
        let tilt = Quat::from_rotation_x(0.6) * Quat::from_rotation_z(-0.3);
        let tilted = upright.with_tilt(tilt.to_array());
        let point = Vec3::new(0.5, -1., 2.);
        let expected = Vec3::new(1., 2., 3.) + 2. * (Quat::from_rotation_y(0.7) * tilt * point);
        let actual = Vec3::from_array(tilted.transform_point(point.to_array()));
        assert!(actual.abs_diff_eq(expected, 1e-5), "{actual} {expected}");
        assert!((tilted.transform_radius(1.5) - 3.).abs() < 1e-6);
        // Room light and weather share the stream without touching the tilt.
        let lit = tilted
            .with_interior_light([0.5; 3])
            .with_weather([0.1; 3], [1.; 3]);
        assert_eq!(lit.transform_point(point.to_array()), actual.to_array());
    }

    #[test]
    fn meteor_transform_carries_a_full_basis_without_room_lighting() {
        let basis = [Vec3::Y, Vec3::Z, Vec3::X].map(|v| v.to_array());
        let caster = Instance::meteor_shadow([2., 4., 6.], 2., basis);
        assert!(caster.is_meteor_shadow());
        assert_eq!(caster.interior_light(), None);
        assert_eq!(caster.transform_point([1., 2., 3.]), [8., 6., 10.]);
        let weather = caster.with_weather([1.; 3], [1.; 3]);
        assert_eq!(weather.transform_point([1., 2., 3.]), [8., 6., 10.]);
        assert!(!Instance::IDENTITY
            .with_interior_light([0.; 3])
            .is_meteor_shadow());
    }

    #[test]
    fn world_planes_preserve_visibility_across_a_rotated_translated_lot() -> Result<()> {
        let camera = CameraView::look_at([0., 3., 8.], [0., 3., 0.], 2., [0.25, 40.])?;
        let origin = Vec3::new(91., 11., 123.);
        let yaw = std::f32::consts::FRAC_PI_2;
        let planes = camera.world_planes(origin.to_array(), yaw).unwrap();
        for local in [
            [0., 3., 0.],
            [0., 3., 10.],
            [0., 3., -40.],
            [0., 3., -30.],
            [9., 3., 0.],
            [0., 10., 0.],
        ] {
            let world = origin + Quat::from_rotation_y(yaw) * Vec3::from_array(local);
            for radius in [0., 1., 4.] {
                let visible = planes
                    .iter()
                    .all(|&[x, y, z, w]| Vec3::new(x, y, z).dot(world) + radius >= -w);
                assert_eq!(
                    visible,
                    camera.sphere_visible(local, radius),
                    "{local:?} {radius}"
                );
            }
        }
        assert!(camera.world_planes(origin.to_array(), f32::NAN).is_none());
        assert!(camera.world_planes([f32::INFINITY; 3], yaw).is_none());
        Ok(())
    }

    #[test]
    fn local_fog_only_blends_air_planes_and_preserves_submerged_rendering() -> Result<()> {
        let base = TerrainFog::new([10., 100., 1.5], [0.2, 0.6, 0.8])?
            .with_underwater(4., 2., 1., [0.1; 3])?;
        let camera = CameraView::look_at([0.; 3], [0., 0., -1.], 1., [0.1, 1000.])?
            .with_terrain_fog(base)
            .with_area_fog([2., 20.], 0.25)
            .with_area_fog([8., 0.], 1.);
        let blended = camera.terrain_fog().unwrap();
        assert_eq!(blended.parameters, [8., 80., 1.5]);
        assert_eq!(blended.horizon, base.horizon);
        assert_eq!(blended.underwater, base.underwater);
        Ok(())
    }

    #[test]
    fn weather_fog_replaces_the_air_and_keeps_the_water() -> Result<()> {
        let sea = TerrainFog::new([10., 100., 1.5], [0.2, 0.6, 0.8])?
            .with_underwater(4., 2., 1., [0.1; 3])?;
        let clear = CameraView::look_at([0.; 3], [0., 0., -1.], 1., [0.1, 1000.])?;
        let weather = |camera: CameraView, falling| {
            camera.with_weather_fog([0., 800., 0.75], [0.5, 0.5, 1.2], falling)
        };
        let fog = weather(clear, 0.5)?.terrain_fog().unwrap().uniforms();
        assert_eq!(fog[..2], [[0., 800., 0.75, 1.], [0.5, 0.5, 1.2, 0.5]]);
        let clear = CameraView::look_at([0.; 3], [0., 0., -1.], 1., [0.1, 1000.])?;
        let wet = weather(clear.with_terrain_fog(sea), 0.)?;
        assert!(wet.area_fog, "objects have to fade as well");
        let wet = wet.terrain_fog().unwrap().uniforms();
        assert_eq!(wet[..2], [[0., 800., 0.75, 1.], [0.5, 0.5, 1.2, 0.]]);
        assert_eq!(wet[2..], sea.uniforms()[2..]);
        let clear = CameraView::look_at([0.; 3], [0., 0., -1.], 1., [0.1, 1000.])?;
        assert!(weather(clear, f32::NAN).is_err());
        Ok(())
    }

    #[test]
    fn terrain_fog_requires_valid_distances_curve_and_color() -> Result<()> {
        let parameters = [0., 200., 1.25];
        let horizon = [0.5, 0., 1.];
        for invalid in [
            [-1., 200., 1.25],
            [200., 200., 1.25],
            [0., f32::INFINITY, 1.25],
            [0., 200., 0.],
        ] {
            assert!(TerrainFog::new(invalid, horizon).is_err());
        }
        assert!(TerrainFog::new(parameters, [0.5, 0., 1.5]).is_err());
        assert!(TerrainFog::new(parameters, [0.5, f32::NAN, 1.]).is_err());
        let fog = TerrainFog::new(parameters, horizon)?;
        let camera = CameraView::look_at([0.; 3], [0., 0., -1.], 1., [0.1, 100.])?;
        assert_eq!(camera.terrain_fog(), None);
        assert_eq!(camera.with_terrain_fog(fog).terrain_fog(), Some(fog));
        assert_eq!(
            fog.uniforms(),
            [[0., 200., 1.25, 1.], [0.5, 0., 1., 0.], [0.; 4], [0.; 4]]
        );
        Ok(())
    }

    #[test]
    fn underwater_fog_accepts_local_height_and_can_be_replaced_by_ordinary_fog() -> Result<()> {
        let fog = TerrainFog::new([0., 200., 1.25], [0.5, 0., 1.])?;
        let tint = [0.25, 1., 0.];
        for [surface, depth, murk] in [
            [f32::NAN, 0.25, 0.],
            [-2., f32::INFINITY, 0.],
            [-2., -0.25, 0.],
            [-2., 0.25, -1.],
        ] {
            assert!(fog.with_underwater(surface, depth, murk, tint).is_err());
        }
        assert!(fog.with_underwater(-2., 0.25, 0., [8.1, 1., 0.]).is_err());
        assert!(fog
            .with_underwater(-2., 0.25, 0., [f32::NAN, 1., 0.])
            .is_err());

        let submerged = fog.with_underwater(-2., 0.25, 0., tint)?;
        assert_eq!(
            submerged.uniforms(),
            [
                [0., 200., 1.25, 1.],
                [0.5, 0., 1., 0.],
                [-2., 0.25, 0., 1.],
                [0.25, 1., 0., 0.],
            ]
        );
        let camera = CameraView::look_at([0.; 3], [0., 0., -1.], 1., [0.1, 100.])?;
        let camera = camera.with_terrain_fog(submerged);
        assert_eq!(camera.terrain_fog(), Some(submerged));
        assert_eq!(camera.with_terrain_fog(fog).terrain_fog(), Some(fog));
        Ok(())
    }

    #[test]
    fn perspective_retains_the_original_non_unit_target() -> Result<()> {
        let eye = [2., 4., 8.];
        let target = [7., 1., -3.];
        let camera = CameraView::look_at(eye, target, 1., [0.1, 100.])?;
        assert_eq!(camera.target(), target);
        Ok(())
    }

    #[test]
    fn horizontal_fov_preserves_side_planes_across_aspects() -> Result<()> {
        let eye = [0.0; 3];
        let target = [0.0, 0.0, -4.0];
        let angle = std::f32::consts::FRAC_PI_2;
        let square = CameraView::look_at_with_horizontal_fov(eye, target, 1.0, [1.0, 20.0], angle)?;
        let wide = CameraView::look_at_with_horizontal_fov(eye, target, 2.0, [1.0, 20.0], angle)?;
        assert!((square.fov_y - angle).abs() < 1e-6);
        assert!((wide.fov_y - 2.0 * 0.5_f32.atan()).abs() < 1e-6);
        for view in [&square, &wide] {
            assert_eq!(view.target(), target);
            assert!(view.sphere_visible([4.5, 0.0, -5.0], 0.1));
            assert!(!view.sphere_visible([5.5, 0.0, -5.0], 0.1));
        }
        let vertically_high = [[-0.1, 2.9, -5.1], [0.1, 3.1, -4.9]];
        assert!(square.aabb_visible(vertically_high));
        assert!(!wide.aabb_visible(vertically_high));
        let default = CameraView::look_at(eye, target, 2.0, [1.0, 20.0])?;
        assert_eq!(default.fov_y, FOV_Y);
        assert_eq!(
            CameraView::cube_faces(Vec3::ZERO, 0.0, [1.0, 20.0])[0].fov_y,
            angle
        );
        Ok(())
    }

    #[test]
    fn rejects_invalid_horizontal_fov() {
        for angle in [0.0, -0.5, std::f32::consts::PI, f32::INFINITY, f32::NAN] {
            assert!(CameraView::look_at_with_horizontal_fov(
                [0.0; 3],
                [0.0, 0.0, -1.0],
                1.0,
                [1.0, 20.0],
                angle
            )
            .is_err());
        }
    }

    #[test]
    fn view_accepts_inside_and_intersecting_boxes() -> Result<()> {
        let camera = CameraView::look_at([0.0; 3], [0.0, 0.0, -1.0], 1.0, [1.0, 20.0])?;
        assert!(camera.aabb_visible([[-0.5, -0.5, -5.0], [0.5, 0.5, -4.0]]));
        assert!(camera.aabb_visible([[1.5, -0.5, -5.0], [2.5, 0.5, -4.0]]));
        assert!(!camera.aabb_visible([[-0.5, -0.5, -22.0], [0.5, 0.5, -21.0]]));
        Ok(())
    }

    #[test]
    fn box_rejects_a_tall_tree_outside_the_side_plane() -> Result<()> {
        let camera = CameraView::look_at([0.0; 3], [0.0, 0.0, -1.0], 1.0, [1.0, 20.0])?;
        let bounds = [[4.0, -8.0, -5.0], [4.5, 8.0, -4.0]];
        let [min, max] = bounds.map(Vec3::from_array);
        let center = (min + max) * 0.5;
        let radius = ((max - min) * 0.5).length();
        assert!(camera.sphere_visible(center.to_array(), radius));
        assert!(!camera.aabb_visible(bounds));
        Ok(())
    }

    #[test]
    fn orthographic_frustum_checks_wgpu_near_plane_and_off_camera_casters() -> Result<()> {
        let camera = CameraView::look_at([0.0; 3], [0.0, 0.0, -1.0], 1.0, [1.0, 20.0])?;
        let light_view =
            Mat4::look_at_rh(Vec3::new(8.0, 0.0, 0.0), Vec3::X * 8.0 - Vec3::Z, Vec3::Y);
        let projection = Mat4::orthographic_rh(-2.0, 2.0, -2.0, 2.0, 1.0, 20.0) * light_view;
        let shadow = ViewFrustum::from_projection(projection.to_cols_array_2d()).unwrap();
        let caster = [[7.5, -0.5, -5.0], [8.5, 0.5, -4.0]];

        assert!(!camera.aabb_visible(caster));
        assert!(shadow.aabb_visible(caster));
        assert!(shadow.sphere_visible([10.125, 0.0, -5.0], 0.25));
        assert!(!shadow.sphere_visible([10.125, 0.0, -5.0], 0.0625));
        assert!(!shadow.aabb_visible([[7.0, -0.5, -0.875], [9.0, 0.5, -0.5]]));
        assert!(shadow.aabb_visible([[7.0, -0.5, -1.25], [9.0, 0.5, -0.75]]));
        assert!(!shadow.sphere_visible([8.0, 0.0, -21.0], 0.25));
        assert!(ViewFrustum::from_projection([[0.0; 4]; 4]).is_none());
        assert!(ViewFrustum::from_projection([[f32::NAN; 4]; 4]).is_none());
        Ok(())
    }
}
