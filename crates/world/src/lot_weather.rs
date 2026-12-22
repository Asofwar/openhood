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
