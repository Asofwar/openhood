//! Current lot presentation. The script host publishes only plain scalar
//! records. Each renderer owns the copy it retains across frames.

use crate::precipitation::Precipitation;

/// Roof light settings in the byte order shared by the lot and scene.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct HouseLights {
    pub enabled: u8,
    pub multicolored: u8,
    pub style: u8,
    pub rgb: [u8; 3],
}

/// Installed lighting adjustments. Zero gamma leaves a channel at its
/// original camera value. The neutral profile preserves a stock scene.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Lighting {
    pub sunlight: f32,
    pub ambient: f32,
    pub gamma: [f32; 3],
    pub probe_saturation: f32,
    pub probe_intensity: f32,
    pub bloom_threshold: f32,
    pub bloom_intensity: f32,
}

impl Default for Lighting {
    fn default() -> Self {
        Self {
            sunlight: 1.,
            ambient: 1.,
            gamma: [0.; 3],
            probe_saturation: -1.,
            probe_intensity: -1.,
            bloom_threshold: -1.,
            bloom_intensity: -1.,
        }
    }
}

/// Distance fog of the sky that hangs over the world, and of what falls.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Haze {
    /// Start, end and curve in metres. All zero while the sky is unknown.
    pub distances: [f32; 3],
    /// Horizon color away from the sun and towards it. May exceed one.
    pub horizon: [[f32; 3]; 2],
    /// How strongly rain, snow or hail dims the distance.
    pub falling: f32,
}

impl Haze {
    /// Whether the sky of this world is known.
    pub fn known(&self) -> bool {
        self.distances[1] > self.distances[0]
    }

    /// The horizon color a camera sees that looks along `forward`.
    pub fn color(&self, forward: [f32; 3], toward_sun: [f32; 3]) -> [f32; 3] {
        let facing: f32 = forward.iter().zip(toward_sun).map(|(a, b)| a * b).sum();
        let t = ((facing + 1.) * 0.5).clamp(0., 1.);
        let [dark, light] = self.horizon;
        std::array::from_fn(|i| dark[i] + (light[i] - dark[i]) * t)
    }
}

/// What the sky gives the water at this hour. Directions are in the axes of
/// the world. All zero while the sky is unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct WaterLight {
    /// The color of the sea itself.
    pub tint: [f32; 3],
    /// Horizon color away from the sun and towards it.
    pub horizon: [[f32; 3]; 2],
    /// Toward the sun, below the horizon at night.
    pub toward_sun: [f32; 3],
    /// Toward the sun or the moon, whichever lights the world.
    pub toward_light: [f32; 3],
    /// The color of their reflection.
    pub glint: [f32; 3],
}

impl WaterLight {
    pub fn known(&self) -> bool {
        self.toward_sun != [0.; 3]
    }
}

/// The sky of one moment and its light on everything outdoors. Directions are
/// in the axes of the world, colors may exceed one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct SkyLight {
    /// Zero while the sky of this world is unknown.
    pub known: u8,
    /// One while the moon and not the sun lights the world. Street lamps and
    /// the windows of far houses glow then.
    pub night: u8,
    /// Game hour of this sky.
    pub hour: f32,
    /// Color of the sun or the moon on surfaces.
    pub light: [f32; 3],
    /// Toward the sun or the moon, whichever lights the world.
    pub toward_light: [f32; 3],
    /// Toward the sun, below the horizon at night.
    pub toward_sun: [f32; 3],
    /// Horizon color away from the sun and towards it.
    pub horizon: [[f32; 3]; 2],
    /// Color high above the horizon, away from the sun and towards it.
    pub zenith: [[f32; 3]; 2],
    /// Ambient light from above and from below.
    pub ambient: [[f32; 3]; 2],
    /// How much the sky itself blooms.
    pub bloom: f32,
    pub dome: SkyDome,
}

/// What stands in the sky of a moment before its colors: the sun, the moon,
/// the stars and the clouds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct SkyDome {
    /// Zero while they are unknown.
    pub known: u8,
    /// The phase of the moon, 0 to 7 from the full one.
    pub phase: u8,
    /// Half the widths of the sun, its halo, the moon and its halo, in shares
    /// of their distance. The moon is opposite the sun. What does not show has
    /// none.
    pub sizes: [f32; 4],
    pub sun: [f32; 3],
    pub halo: [f32; 3],
    /// How bright the stars and the moon are.
    pub stars: f32,
    pub moon: f32,
    /// The turn of the stars round the axis Z and then round X, in radians.
    pub star_turn: [f32; 2],
    /// The lower and the upper clouds.
    pub clouds: [CloudLayer; 2],
}

/// One layer of clouds: where the noise is above the threshold, a cloud is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct CloudLayer {
    /// How far the noise has drifted, in repeats.
    pub offset: [f32; 2],
    pub threshold: f32,
    /// The larger, the softer its edge. Below one.
    pub sharpness: f32,
    /// Away from the sun and towards it, the same two at the horizon, and the
    /// shadow in the cloud.
    pub tints: [[f32; 3]; 5],
}

/// The color of the sun or the moon on surfaces through the whole day, as
/// the weather of this moment has it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct LightDay([[f32; 3]; Self::STEPS]);

impl Default for LightDay {
    fn default() -> Self {
        Self([[0.; 3]; Self::STEPS])
    }
}

impl LightDay {
    const STEPS: usize = 120;

    /// Reads the light at every fifth of an hour.
    pub fn new(mut at: impl FnMut(f32) -> [f32; 3]) -> Self {
        Self(std::array::from_fn(|step| at(step as f32 / 5.)))
    }

    pub fn at(&self, hour: f32) -> [f32; 3] {
        let step = hour.rem_euclid(24.) * 5.;
        let from = step as usize % Self::STEPS;
        let [a, b] = [from, (from + 1) % Self::STEPS].map(|step| self.0[step]);
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * step.fract())
    }
}

/// Fixed-size data for a live lot. Indoor and outdoor visibility are
/// independent. The renderer also receives the normal active/focus gates.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Environment {
    pub shell_revision: u64,
    pub show_interior: u8,
    pub show_exterior: u8,
    pub force_visibility: u8,
    pub use_shell: u8,
    pub highlight: [f32; 3],
    pub lights: HouseLights,
    pub lighting: Lighting,
    pub fog_fade_ms: i32,
    pub hour: f32,
    pub elapsed: f64,
    pub snow: f32,
    pub leaf_loss: f32,
    pub foliage_color: f32,
    pub precipitation: Precipitation,
    pub haze: Haze,
    pub water: WaterLight,
    /// The sky now and at the next hour the outdoor reflection is taken for.
    pub sky: [SkyLight; 2],
    pub light_day: LightDay,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            shell_revision: 0,
            show_interior: 1,
            show_exterior: 1,
            force_visibility: 0,
            use_shell: 0,
            highlight: [1.; 3],
            lights: HouseLights::default(),
            lighting: Lighting::default(),
            fog_fade_ms: 0,
            hour: 0.,
            elapsed: 0.,
            snow: 0.,
            leaf_loss: 0.,
            foliage_color: 0.,
            precipitation: Precipitation::default(),
            haze: Haze::default(),
            water: WaterLight::default(),
            sky: [SkyLight::default(); 2],
            light_day: LightDay::default(),
        }
    }
}

/// An object's fog is anchored at its world position when registered.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AreaFog {
    pub position: [f32; 3],
    pub planes: [f32; 2],
    pub radii: [f32; 2],
    pub hours: [f32; 2],
}

impl AreaFog {
    /// Weight of one emitter. The core can weigh more than one when
    /// several areas overlap. Only the final scene blend saturates.
    pub fn influence(&self, eye: [f32; 3], hour: f32) -> f32 {
        let [start, end] = self.hours;
        let time = if start >= 0. && end >= 0. && (start - end).abs() >= 0.1 {
            (hour - start).clamp(0., 1.) * (end - hour).clamp(0., 1.)
        } else {
            1.
        };
        let distance = eye
            .into_iter()
            .zip(self.position)
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f32>()
            .sqrt();
        let [inner, outer] = self.radii;
        if distance >= outer || time < 0.01 {
            0.
        } else if distance < inner {
            (1. + (inner - distance) / inner) * time
        } else {
            (outer - distance) / (outer - inner) * time
        }
    }

    /// Average the planes by area weight and blend the result into the
    /// installed camera fog by the strongest area's contribution.
    pub fn blend(areas: &[Self], eye: [f32; 3], hour: f32) -> Option<([f32; 2], f32)> {
        let (mut total, mut strongest, mut sum) = (0., 0_f32, [0.; 2]);
        for area in areas {
            let w = area.influence(eye, hour);
            total += w;
            strongest = strongest.max(w);
            for (out, plane) in sum.iter_mut().zip(area.planes) {
                *out += w * plane;
            }
        }
        (total >= 0.01).then(|| (sum.map(|v| v / total), strongest.min(1.)))
    }
}

/// Room ids are unsigned words at the renderer boundary.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Room {
    pub id: u16,
    pub fog: u8,
    pub strobe: u8,
    pub black_light: u8,
    pub delay: f32,
}

/// Visible sectors of the active build grid. Bits run clockwise from
/// the north edge of a tile. Heights follow the same order as Cover.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GridCell {
    pub cell: [u8; 2],
    pub sectors: u8,
    pub heights: [f32; 4],
}

/// One sparse floor coverage entry. Vertices run around the tile in
/// the order (0,0), (0,1), (1,1), (1,0).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cover {
    pub cell: [u8; 2],
    pub leaves: u8,
    pub snow: u8,
    /// Quarters with snow: 1 towards -z, 2 towards +x, 4 towards +z, 8
    /// towards -x.
    pub snow_quarters: u8,
    pub heights: [f32; 4],
}

/// A model with a script highlight or a snow exclusion.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Model {
    pub guid: u64,
    pub highlight: u8,
    pub exclude_snow: u8,
}

/// Owned weather for one render submission, independent of the host lock.
#[derive(Default, Debug)]
pub struct Snapshot {
    pub environment: Environment,
    pub rooms: Vec<Room>,
    pub grid: Vec<GridCell>,
    pub areas: Vec<AreaFog>,
    pub cover: Vec<Cover>,
    pub models: Vec<Model>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_horizon_is_lighter_towards_the_sun() {
        let haze = Haze {
            horizon: [[0., 1., 0.5], [1., 0., 0.5]],
            ..Default::default()
        };
        let sun = [0., 0.6, 0.8];
        assert_eq!(haze.color(sun, sun), [1., 0., 0.5]);
        assert_eq!(haze.color(sun.map(|axis| -axis), sun), [0., 1., 0.5]);
        assert_eq!(haze.color([1., 0., 0.], sun), [0.5; 3]);
    }

    #[test]
    fn the_light_of_a_day_goes_on_over_midnight() {
        let day = LightDay::new(|hour| [hour, 0., 1.]);
        assert_eq!(day.at(12.), [12., 0., 1.]);
        assert!((day.at(12.3)[0] - 12.3).abs() < 1e-4);
        assert!((day.at(23.9)[0] - 11.9).abs() < 1e-3);
        assert_eq!(day.at(24.), day.at(0.));
    }

    #[test]
    fn area_fog_respects_time_fades_and_the_outer_radius() {
        let fog = AreaFog {
            radii: [2., 6.],
            hours: [1., 5.],
            planes: [1., 8.],
            ..Default::default()
        };
        assert_eq!(fog.influence([0.; 3], 12.), 0.);
        assert_eq!(fog.influence([0.; 3], 1.5), 1.);
        assert_eq!(fog.influence([4., 0., 0.], 3.), 0.5);
        assert_eq!(fog.influence([0., 0., 6.], 3.), 0.);
        assert_eq!(AreaFog::blend(&[fog], [0.; 3], 3.), Some(([1., 8.], 1.)));
        assert_eq!(AreaFog::blend(&[fog], [0.; 3], 7.), None);
    }
}
