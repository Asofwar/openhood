//! Select a Swarm sprite technique using its draw state and the published view.
use anyhow::{ensure, Result};
use glam::Vec3;
use oh_render::preview::{CameraView, ParticleVelocityBasis, SceneLight};
use oh_scriptcore::particle_frame::{ParticlePacketV1, ParticlePacketV2};
use oh_ui::lot_data::viewer::OpenLot;

pub(super) struct Projection<'a> {
    pub camera_axes: [[f32; 3]; 2],
    pub forward: Vec3,
    pub local_vector: &'a dyn Fn(Vec3) -> Vec3,
    pub light_at: &'a dyn Fn([f32; 3], u64) -> Option<[f32; 3]>,
}

pub(super) struct Draw {
    pub basis: Option<ParticleVelocityBasis>,
    pub light: Option<[f32; 3]>,
}

impl Projection<'_> {
    pub fn project(
        &self,
        p: &ParticlePacketV1,
        v2: Option<&ParticlePacketV2>,
        position: [f32; 3],
        parent: u64,
    ) -> Result<Option<Draw>> {
        if p.texture_type != oh_formats::types::DDS
            || p.texture_group != 0
            || p.format != 0
            || !matches!((p.mode, p.layer), (0xc0, 0 | 1 | 3) | (0xc4, 0))
            || p.buffer != 0
            || p.mode_word != 0
            || p.mode_byte != 0
            || p.sort_offset != 0.
            || p.secondary != u64::MAX
        {
            return Ok(None);
        }
        let Some(v) = v2 else {
            // V1 has no orientation fields. Keep its one verified camera-facing row.
            return Ok(
                (p.mode == 0xc4 && p.flags == 1 && p.primary == 0x7944_5694_8d5d_8ef7).then_some(
                    Draw {
                        basis: None,
                        light: None,
                    },
                ),
            );
        };
        // Bit 0 selects Particle instead of ParticleLight. Bit 5 does not
        // suppress the main colour pass, which is the only one drawn here.
        let light = match p.flags {
            1 | 0x21 => None,
            0 => match (self.light_at)(position, parent) {
                Some(rgb) => Some(rgb),
                None => return Ok(None),
            },
            _ => return Ok(None),
        };
        ensure!(v.velocity_stretch.is_finite(), "invalid particle stretch");
        let vector = |value| (self.local_vector)(Vec3::from_array(value));
        let axes = match v.align_mode {
            0 if v.velocity_stretch == 0. => return Ok(Some(Draw { basis: None, light })),
            0 => self.camera_axes,
            1 | 5 => v.emitter_axes.map(|axis| vector(axis).to_array()),
            6 => {
                let up = vector(v.emitter_axes[1]);
                let side = up.cross(self.forward);
                let side = side / (side.length() + 0.1);
                [side.to_array(), up.to_array()]
            }
            _ => return Ok(None),
        };
        let velocity = vector(v.velocity);
        ensure!(
            velocity.is_finite() && axes.iter().flatten().all(|x| x.is_finite()),
            "invalid particle velocity or orientation"
        );
        Ok(Some(Draw {
            light,
            basis: Some(ParticleVelocityBasis {
                axes,
                velocity: velocity.to_array(),
                stretch: v.velocity_stretch,
            }),
        }))
    }
}

pub(super) fn attached_light(
    lot: &OpenLot,
    parent: u64,
    actor: Option<(u32, [f32; 3])>,
    exterior: Option<[f32; 3]>,
) -> (Option<[f32; 3]>, &'static str) {
    let Some(exterior) = exterior else {
        return (None, "lighting-profile");
    };
    match lot.particle_object_light(parent, actor) {
        Ok(None) => (Some(exterior), "exterior"),
        Ok(Some(rig)) => {
            let rgb =
                Vec3::from_array(rig.ambient) + Vec3::from_array(rig.direct) * rig.direction[1];
            (Some(rgb.to_array()), "interior")
        }
        Err(state) => (None, state),
    }
}

/// Ordinary exterior minimum-tier light. The fogged and custom profile
/// variants require their own parameters, absent from this frame interface.
pub(super) fn exterior_light(camera: &CameraView, light: SceneLight) -> Option<[f32; 3]> {
    static DEFAULT_PROFILE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var_os("OPENHOOD_GAME_DIR").is_some_and(|root| {
            !root.is_empty()
                && std::path::Path::new(&root)
                    .join("GameData/Shared/NonPackaged/Ini/LightingCommon.ini")
                    .try_exists()
                    .is_ok_and(|exists| !exists)
        })
    });
    if !*DEFAULT_PROFILE || camera.terrain_fog().is_some() {
        return None;
    }
    let direction = Vec3::from_array(light.toward_light).try_normalize()?;
    Some(minspec_light(Vec3::from_array(camera.sun_color()), direction.y).to_array())
}

fn minspec_light(sun: Vec3, toward_y: f32) -> Vec3 {
    let ambient = (sun * 0.75).max(Vec3::new(0.2, 0.2, 0.4));
    sun * (0.35 * toward_y) + ambient
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exterior_minimum_light_uses_the_vertical_component_and_the_night_floor() {
        assert_eq!(minspec_light(Vec3::ZERO, 1.), Vec3::new(0.2, 0.2, 0.4));
        let sunlight = Vec3::new(1., 0.1, 0.2);
        assert!(minspec_light(sunlight, 0.5).abs_diff_eq(Vec3::new(0.925, 0.2175, 0.435), 1e-6));
        // Saturation belongs after sampling the texture in the fragment shader.
        assert!(minspec_light(Vec3::ONE, 1.).abs_diff_eq(Vec3::splat(1.1), 1e-6));
    }
}
