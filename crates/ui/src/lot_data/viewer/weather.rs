//! Apply live lot state to the main and reflection passes. Neither the
//! script callback nor a pointer into its data is retained here.
use anyhow::Result;
use std::time::Instant;

use glam::Vec3;
use oh_render::preview::{CameraView, GammaCurve, PartLighting, SceneLight, WaterLight};
use oh_world::lot_lighting_lights::LightingSun;
use oh_world::lot_weather::{AreaFog, Environment, Haze, Snapshot};

use super::{
    interior_lightmaps::LightmapRooms, sky, BuildingView, CharacterFrame, LotProjection, OpenLot,
    Structures,
};

mod black_light;
mod overlays;
pub(super) use overlays::Pass;

#[derive(Default)]
pub(super) struct Weather {
    pub(super) state: Snapshot,
    overlays: overlays::Overlays,
    black_light: Option<[[f32; 4]; 2]>,
    pub(super) glow: sky::Glow,
}

/// Whether the reflection has to be taken again. It is not for the light of
/// the weather, which only filters the last one.
fn shows_other_parts(old: &Environment, new: &Environment) -> bool {
    old.show_interior != new.show_interior || old.show_exterior != new.show_exterior
}

impl Weather {
    /// Game hour, noon without a running game.
    pub(super) fn hour(&self) -> f32 {
        let [now, _] = self.state.environment.sky;
        if now.known != 0 {
            now.hour
        } else {
            12.
        }
    }

    /// The light of the hour on the windows of a lot that is turned by `yaw`.
    pub(super) fn window_sun(&self, yaw: f32) -> Option<LightingSun> {
        let environment = &self.state.environment;
        let [now, _] = environment.sky;
        let [dark, light] = now.zenith;
        (now.known != 0).then(|| LightingSun {
            direction: sky::to_lot(now.toward_light, yaw).to_array(),
            color: (now.light).map(|channel| channel * environment.lighting.sunlight),
            sky: Some([light, dark]),
            hour: now.hour,
        })
    }

    pub(super) fn exterior(&self) -> bool {
        self.state.environment.show_exterior != 0
    }

    fn visible(&self, inside: bool) -> bool {
        if inside {
            self.state.environment.show_interior != 0
        } else {
            self.exterior()
        }
    }

    pub(super) fn actor(&self, actor: Option<&CharacterFrame>, rooms: &LightmapRooms) -> bool {
        let env = self.state.environment;
        if env.use_shell != 0 {
            return false;
        }
        if env.show_interior == env.show_exterior {
            return env.show_interior != 0;
        }
        let inside = actor.is_some_and(|frame| {
            let [x, _, z] = frame.position;
            rooms.floor(frame.level, [x, z]).is_some()
        });
        self.visible(inside)
    }

    pub(super) fn filter(&self, structures: &Structures, visible: &mut Vec<usize>) {
        if !self.exterior() || !self.visible(true) {
            visible.retain(|&index| {
                self.visible(structures.parts()[index].lighting == PartLighting::Interior)
            });
        }
    }
}

impl OpenLot {
    /// Generation of the loaded lot exterior, independent of save revision.
    pub fn shell_revision(&self) -> u64 {
        self.weather.state.environment.shell_revision
    }

    /// An invalidated save atlas cannot describe the updated lot. For that
    /// case the exterior is rebuilt from the current structures and the
    /// coarsest available models, including newly created placements.
    pub fn weather_view(&self, requested: BuildingView) -> BuildingView {
        let env = self.weather.state.environment;
        if env.use_shell == 0 {
            requested
        } else if self.has_saved_exterior()
            && (env.shell_revision == 0 || self.structures.is_none())
        {
            BuildingView::SavedExterior
        } else {
            BuildingView::Exterior
        }
    }

    /// Lets go of the rain of a lot that is not shown.
    pub fn release_rain(&mut self) {
        self.rain = Default::default();
    }

    /// Install the complete live snapshot, including an empty snapshot
    /// when returning to the static viewer.
    pub fn set_weather(&mut self, mut state: Snapshot) {
        state.models.sort_unstable_by_key(|model| model.guid);
        if state.environment.use_shell != 0 {
            state.environment.show_interior = 0;
        }
        let env = state.environment;
        if let Some(job) = &mut self.lot_lighting {
            job.set_room_effects(&state.rooms, env.elapsed, env.fog_fade_ms);
        }
        if !self.minspec_shaders
            && self.weather.black_light.is_none()
            && state.rooms.iter().any(|room| room.black_light != 0)
        {
            self.weather.black_light = Some(black_light::load().unwrap_or_else(|error| {
                self.structure_issues
                    .push(format!("Black light: {error:#}"));
                [[0.; 4]; 2]
            }));
        }
        let (inside, outside) = (env.show_interior != 0, env.show_exterior != 0);
        self.objects.set_lot_visibility(inside, outside);
        self.objects.set_exterior_lod(env.use_shell != 0);
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.set_lot_visibility(inside, outside);
            probe.objects.set_exterior_lod(env.use_shell != 0);
            let old = self.weather.state.environment;
            probe
                .target
                .set_diffuse_filter([env.lighting.probe_saturation, env.lighting.probe_intensity]);
            if shows_other_parts(&old, &env) {
                probe.requested_at = None;
                if let Some(clock) = &mut probe.clock {
                    clock.restart();
                }
            }
        }
        self.weather.glow.follow(&env.sky[0], Instant::now());
        self.follow_sky(env.sky);
        self.weather
            .overlays
            .invalidate(&self.weather.state, &state);
        self.weather.state = state;
    }

    /// Fades the scene into the horizon the sky and the scripts ask for. The
    /// draw distance bounds the fog as it does without weather.
    fn haze_camera(&self, camera: CameraView, haze: &Haze) -> Result<CameraView> {
        let [eye, target] = [camera.eye(), camera.target()].map(Vec3::from_array);
        let distances = match self.start.projection {
            LotProjection::Installed(Some(profile)) => {
                profile.fog_parameters(haze.distances, eye.distance(target))
            }
            _ => None,
        };
        let toward_sun = camera.sky_gradient().map_or_else(
            || Vec3::from_array(SceneLight::default().toward_light).normalize_or_zero(),
            |sky| Vec3::from_array(sky.toward_sun()),
        );
        let forward = (target - eye).normalize_or_zero();
        let distances = distances.unwrap_or(haze.distances);
        let horizon = haze.color(forward.to_array(), toward_sun.to_array());
        let camera = match self.start.clear_noon_fog {
            Some(clear) => camera.with_terrain_fog(clear.over_water(distances, horizon)?),
            None => camera,
        };
        camera.with_weather_fog(distances, horizon, haze.falling)
    }

    /// Apply script lighting to a newly projected view. Fog emitters are
    /// in world coordinates while the scene camera is lot-local.
    pub fn weather_camera(&self, camera: CameraView) -> Result<CameraView> {
        self.script_light(self.sky_camera(camera)?)
    }

    /// The same without the light of the sky, for the Sim in Create a Sim.
    pub fn studio_camera(&self, camera: CameraView) -> Result<CameraView> {
        self.script_light(camera)
    }

    fn script_light(&self, mut camera: CameraView) -> Result<CameraView> {
        let state = &self.weather.state;
        if let Some(coefficients) = self.weather.black_light {
            camera = camera.with_black_light(coefficients);
        }
        let light = state.environment.lighting;
        let haze = state.environment.haze;
        if haze.known() {
            camera = self.haze_camera(camera, &haze)?;
        }
        if let Some((planes, weight)) = self
            .camera_world_pose(&camera)
            .and_then(|(eye, _)| AreaFog::blend(&state.areas, eye, state.environment.hour))
        {
            camera = camera.with_area_fog(planes, weight);
        }
        let water = state.environment.water;
        if water.known() {
            camera = camera.with_water_light(water_light(&water, self.probe_yaw))?;
        }
        if light.sunlight != 1. {
            let sun = camera.sun_color().map(|value| value * light.sunlight);
            camera = camera.with_sun_color(sun);
        }
        let bloom = self
            .profile_bloom
            .filter(|_| light.bloom_threshold >= 0. && light.bloom_intensity >= 0.);
        if light.gamma.iter().any(|v| *v > 0.) || bloom.is_some() {
            let mut gamma = camera.gamma_curve().map_or(
                super::installed::daylight::DEFAULT_GAMMA,
                GammaCurve::channels,
            );
            for (channel, value) in gamma.iter_mut().zip(light.gamma) {
                if value > 0. {
                    *channel = value;
                }
            }
            camera = camera.with_gamma_curve(GammaCurve::new(gamma)?);
            if let Some(high) = bloom {
                camera = camera.with_bloom(high);
            }
        }
        Ok(camera
            .with_lot_tint(self.lot_extent, state.environment.highlight)
            .with_light_profile(
                light.ambient,
                light.sunlight,
                [light.bloom_threshold, light.bloom_intensity],
            ))
    }
}

/// The light of the water in the axes of a lot that is turned by `yaw`.
fn water_light(world: &oh_world::lot_weather::WaterLight, yaw: f32) -> WaterLight {
    let local = |direction| sky::to_lot(direction, yaw).to_array();
    WaterLight {
        tint: world.tint,
        horizon: world.horizon,
        toward_sun: local(world.toward_sun),
        toward_light: local(world.toward_light),
        glint: world.glint,
    }
}

#[cfg(test)]
mod tests {
    use super::super::ClearNoonFog;
    use super::*;
    use oh_render::preview::TerrainFog;

    #[test]
    fn a_storm_brings_the_tint_of_the_sea_closer_to_its_horizon() -> Result<()> {
        let sea = ClearNoonFog {
            authored: [30., 4500., 1.],
            horizon: [0.4, 0.5, 0.7],
            sea_surface_y: -3.,
            water_color: Some([0., 0.1, 0.2]),
        };
        let tinted = |weight: f32, tint| {
            let depth = 5. * weight;
            move |fog: TerrainFog| fog.with_underwater(-3., depth, 0.04, tint)
        };
        // Beyond 2100 m the tint is the water alone.
        let clear = [30., 4500., 1.];
        let fog = TerrainFog::new(clear, sea.horizon)?;
        assert_eq!(
            sea.over_water(clear, sea.horizon)?,
            tinted(1., [0., 0.1, 0.2])(fog)?
        );
        // At 1100 m it lies half way to the horizon of the storm.
        let storm = [0., 1100., 0.75];
        let horizon = [1.5, 0.5, 0.6];
        let fog = TerrainFog::new(storm, [0.; 3])?.with_weather(storm, horizon, 0.)?;
        assert_eq!(
            sea.over_water(storm, horizon)?,
            tinted(0.5, [0.75, 0.3, 0.4])(fog)?
        );
        Ok(())
    }

    #[test]
    fn a_turned_lot_sees_the_sun_of_the_world_over_its_water() {
        let world = oh_world::lot_weather::WaterLight {
            toward_sun: [1., 0., 0.],
            toward_light: [0., 1., 0.],
            tint: [0.1, 0.2, 0.3],
            ..Default::default()
        };
        assert!(world.known() && !oh_world::lot_weather::WaterLight::default().known());
        let turned = water_light(&world, std::f32::consts::FRAC_PI_2);
        // The Z axis of such a lot points along the X axis of the world.
        let sun = Vec3::from_array(turned.toward_sun);
        assert!(sun.distance(Vec3::Z) < 1e-6, "{sun}");
        let light = Vec3::from_array(turned.toward_light);
        assert!(light.distance(Vec3::Y) < 1e-6, "{light}");
        assert_eq!(turned.tint, world.tint);
    }

    #[test]
    fn a_fade_of_the_light_does_not_take_the_reflection_again() {
        let old = Environment::default();
        let mut new = old;
        new.lighting.probe_saturation = 0.7;
        new.lighting.probe_intensity = 0.2;
        assert!(!shows_other_parts(&old, &new));
        new.show_exterior = 0;
        assert!(shows_other_parts(&old, &new));
    }
}
