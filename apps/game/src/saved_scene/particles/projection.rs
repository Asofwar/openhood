//! Select a Swarm sprite technique using its draw state and the published view.
use std::{
    io::Write,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{ensure, Result};
use glam::Vec3;
use oh_render::preview::{
    CameraView, ParticleAlign, ParticleBlend, ParticleFluid, ParticleVelocityBasis, SceneLight,
};
use oh_scriptcore::particle_frame::{ParticleFluidV1, ParticlePacketV1, ParticlePacketV2};
use oh_ui::lot_data::viewer::OpenLot;

pub(super) struct Projection<'a> {
    pub camera_axes: [[f32; 3]; 2],
    pub forward: Vec3,
    pub local_vector: &'a dyn Fn(Vec3) -> Vec3,
    pub light_at: &'a dyn Fn([f32; 3], u64) -> Option<[f32; 3]>,
    /// The direction toward the light that glints on a refractive sprite and
    /// its color, black while the light of the place is not known.
    pub glint_at: &'a dyn Fn([f32; 3], u64) -> Glint,
}

pub(super) type Glint = ([f32; 3], [f32; 3]);

pub(super) struct Draw {
    pub blend: ParticleBlend,
    pub basis: Option<ParticleVelocityBasis>,
    pub light: Option<[f32; 3]>,
}

/// How the original draws a mode; `None` for the modes without a reading here.
fn blend(p: &ParticlePacketV1) -> Option<ParticleBlend> {
    use ParticleBlend::*;
    // Only `clipAlpha` has an argument that is not a texture: its opacity.
    let clipped = p.mode == 0xcb;
    if !clipped && p.mode_word != 0 {
        return None;
    }
    Some(match p.mode {
        0xc0 => Alpha,
        0xc1 => AlphaBehind,
        0xc2 => AlphaOnTop,
        0xc3 => Cutout,
        0xc4 => Additive,
        0xc5 => AdditiveBehind,
        0xc6 => AdditiveOnTop,
        0xcb => Clipped(Some(f32::from_bits(p.mode_word)).filter(|x| x.is_finite())?),
        0xd1 => Subtractive,
        _ => return None,
    })
}

/// A sprite of a refractive material. The light is filled in later.
fn fluid(p: &ParticlePacketV1, material: &ParticleFluidV1) -> Option<ParticleFluid> {
    let m = material;
    let numbers = [
        m.alpha_cutoff,
        m.clip_alpha_opacity,
        m.refraction_distortion_scale,
        m.specular_scale,
        m.edge_darkening,
        m.multiply_value,
        m.additive_value,
    ];
    (p.mode == 0xd0 && p.mode_word == 0 && numbers.iter().all(|n| n.is_finite())).then_some(
        ParticleFluid {
            normal: (oh_formats::types::DDS, 0, m.normal_instance),
            alpha_cutoff: m.alpha_cutoff,
            opacity: m.clip_alpha_opacity,
            distortion: m.refraction_distortion_scale,
            highlight: m.specular_scale,
            edge_darkening: m.edge_darkening,
            multiply: m.multiply_value,
            add: m.additive_value,
            light: ([0.; 3], [0.; 3]),
        },
    )
}

/// The authored name of a draw mode that is not drawn.
fn mode_name(mode: u8) -> &'static str {
    match mode & 0x3f {
        7 => "modulate",
        8 => "normalMap",
        9 => "depthNormalMap",
        10 => "alphaTestDissolve",
        12..=15 => "user",
        16 => "material",
        _ => "unknown",
    }
}

/// Whether `mode` comes here for the first time.
fn first_time(seen: &AtomicU64, mode: u8) -> bool {
    let bit = 1 << (mode & 0x3f);
    seen.fetch_or(bit, Ordering::Relaxed) & bit == 0
}

impl Projection<'_> {
    pub fn project(
        &self,
        p: &ParticlePacketV1,
        v2: Option<&ParticlePacketV2>,
        material: Option<&ParticleFluidV1>,
        position: [f32; 3],
        parent: u64,
    ) -> Result<Option<Draw>> {
        let fluid = material.and_then(|material| fluid(p, material));
        let Some(mut blend) = blend(p).or(fluid.map(ParticleBlend::Fluid)) else {
            static SEEN: AtomicU64 = AtomicU64::new(0);
            if first_time(&SEEN, p.mode) {
                let _ = writeln!(
                    std::io::stdout().lock(),
                    "BOOT_STAGE\tEffect sprites of draw mode {} ({}) are not drawn",
                    p.mode & 0x3f,
                    mode_name(p.mode)
                );
            }
            return Ok(None);
        };
        if p.texture_type != oh_formats::types::DDS
            || p.texture_group != 0
            || p.format != 0
            || p.buffer != 0
            || p.mode_byte != 0
            || !p.sort_offset.is_finite()
            || p.secondary != u64::MAX
        {
            return Ok(None);
        }
        let Some(v) = v2 else {
            // V1 has no orientation fields. Keep its one verified camera-facing row.
            return Ok(
                (p.mode == 0xc4 && p.flags == 1 && p.primary == 0x7944_5694_8d5d_8ef7).then_some(
                    Draw {
                        blend,
                        basis: None,
                        light: None,
                    },
                ),
            );
        };
        // PickParticle samples the texture alpha without applying a light rig.
        let light = match p.flags {
            // Its shader has a glint of the light instead.
            0 if fluid.is_some() => None,
            0x80 | 0x81 => None,
            1 | 0x21 => None,
            0 => match (self.light_at)(position, parent) {
                Some(rgb) => Some(rgb),
                None => return Ok(None),
            },
            _ => return Ok(None),
        };
        if let ParticleBlend::Fluid(fluid) = &mut blend {
            fluid.light = (self.glint_at)(position, parent);
        }
        ensure!(v.velocity_stretch.is_finite(), "invalid particle stretch");
        let vector = |value| (self.local_vector)(Vec3::from_array(value));
        let (align, axes) = match v.align_mode {
            0 if v.velocity_stretch == 0. => {
                return Ok(Some(Draw {
                    blend,
                    basis: None,
                    light,
                }))
            }
            0 => (ParticleAlign::Camera, self.camera_axes),
            1 | 5 => (
                ParticleAlign::Fixed,
                v.emitter_axes.map(|axis| vector(axis).to_array()),
            ),
            6 => (
                ParticleAlign::Upright,
                ParticleVelocityBasis::upright_axes(vector(v.emitter_axes[1]), self.forward),
            ),
            _ => return Ok(None),
        };
        let velocity = vector(v.velocity);
        ensure!(
            velocity.is_finite() && axes.iter().flatten().all(|x| x.is_finite()),
            "invalid particle velocity or orientation"
        );
        Ok(Some(Draw {
            blend,
            light,
            basis: Some(ParticleVelocityBasis {
                axes,
                align,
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

/// The one light that glints on a refractive sprite: the sun, or the light of
/// the room its parent stands in.
pub(super) fn glint(
    lot: &OpenLot,
    (position, parent): ([f32; 3], u64),
    actor: Option<(u32, [f32; 3])>,
    sun: Glint,
) -> Glint {
    let dark = ([0.; 3], [0.; 3]);
    if parent == 0 {
        return if lot.outside_all_rooms(position) {
            sun
        } else {
            dark
        };
    }
    match lot.effect_room_light(parent, actor) {
        Ok(None) => sun,
        Ok(Some(rig)) => (rig.direction, rig.direct),
        Err(_) => dark,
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
    fn a_mode_that_is_not_drawn_is_named_once() {
        let seen = AtomicU64::new(0);
        let modes = [0xd0, 0xc7, 0xd0, 0xc7];
        assert_eq!(
            modes.map(|mode| first_time(&seen, mode)),
            [true, true, false, false]
        );
        assert_eq!(mode_name(0xd0), "material");
    }

    #[test]
    fn exterior_minimum_light_uses_the_vertical_component_and_the_night_floor() {
        assert_eq!(minspec_light(Vec3::ZERO, 1.), Vec3::new(0.2, 0.2, 0.4));
        let sunlight = Vec3::new(1., 0.1, 0.2);
        assert!(minspec_light(sunlight, 0.5).abs_diff_eq(Vec3::new(0.925, 0.2175, 0.435), 1e-6));
        // Saturation belongs after sampling the texture in the fragment shader.
        assert!(minspec_light(Vec3::ONE, 1.).abs_diff_eq(Vec3::splat(1.1), 1e-6));
    }
}
