//! The sky of the running game: its light on the scene and the hours at which
//! the outdoor reflection is taken.
use std::time::{Duration, Instant};

use anyhow::Result;
use glam::{Quat, Vec3};
use oh_render::preview::{CameraView, GammaCurve, SkyBodies, SkyClouds, SkyGradient};
use oh_world::lot_weather::{LightDay, SkyDome, SkyLight};

use super::{
    installed, load_default_diffuse_probe, load_sky_reflection_placeholder, wgpu, OpenLot,
    SceneRenderer,
};

/// A capture is at most this many hours ahead of the clock.
const FARTHEST: f32 = 4.25;
/// The last capture may be this many hours old. One that is older, or too far
/// ahead, belongs to a clock that has been set.
const OLDEST: f32 = 1.;
/// So many times the change of the light a capture was taken for, and the
/// weather has changed: the reflection of now is needed.
const WEATHER_CHANGE: f32 = 2.;

/// When the outdoor reflection is taken and how it changes into the next one:
/// at first for now, then always for an hour ahead, which the scene reaches as
/// the clock does.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ReflectionClock {
    now: SkyLight,
    next: SkyLight,
    /// The light of every hour in the weather of now.
    day: LightDay,
    /// The sky a running capture is for.
    begun: Option<SkyLight>,
    /// The hour of the last capture and that at which it was finished.
    last: Option<(f32, f32)>,
    /// How much the light was to change until the hour of a capture when the
    /// running and when the last one began.
    changes: [f32; 2],
    /// The scene has changed since: the next capture is for now.
    stale: bool,
}

/// Hours from one hour of the day to the next `to`.
fn hours(from: f32, to: f32) -> f32 {
    (to - from).rem_euclid(24.)
}

impl ReflectionClock {
    fn set(&mut self, [now, next]: [SkyLight; 2], day: LightDay) {
        (self.now, self.next, self.day) = (now, next, day);
    }

    /// How much the light changes from now until an hour.
    fn change(&self, hour: f32) -> f32 {
        let (now, then) = (self.day.at(self.now.hour), self.day.at(hour));
        now.iter().zip(then).map(|(a, b)| (a - b).abs()).sum()
    }

    /// Takes the reflection of the scene as it is now. Until it is there the
    /// last captures go on as they were.
    pub(super) fn restart(&mut self) {
        self.stale = true;
    }

    /// The sky the next capture is for, while none is needed nothing.
    fn due(&self) -> Option<SkyLight> {
        if self.stale {
            return Some(self.now);
        }
        if self.begun.is_some() {
            return None;
        }
        let Some((hour, _)) = self.last else {
            return Some(self.now);
        };
        if hours(hour, self.now.hour) < OLDEST {
            return Some(self.next);
        }
        // The margin is for the rounding of an even light.
        let expected = WEATHER_CHANGE * self.changes[1] + 1e-4;
        let moved = hours(self.now.hour, hour) > FARTHEST;
        (moved || self.change(hour) > expected).then_some(self.now)
    }

    /// A capture that has begun but waits for its models is due as well.
    pub(super) fn until_due(&self) -> Duration {
        if self.begun.is_some() || self.due().is_some() {
            Duration::ZERO
        } else {
            Duration::from_millis(100)
        }
    }

    /// A capture starts, again if another one was running.
    pub(super) fn begin(&mut self) -> Option<SkyLight> {
        if let Some(sky) = self.due() {
            self.changes[0] = self.change(sky.hour);
            self.begun = Some(sky);
        }
        self.stale = false;
        self.begun
    }

    /// The running capture is finished.
    pub(super) fn arrived(&mut self) {
        if let Some(sky) = self.begun.take() {
            self.last = Some((sky.hour, self.now.hour));
            self.changes[1] = self.changes[0];
        }
    }

    /// The running capture gave nothing. The next hour tries again.
    pub(super) fn failed(&mut self) {
        if let Some(sky) = self.begun.take() {
            self.last = Some((sky.hour, sky.hour));
            self.changes[1] = self.changes[0];
        }
    }

    /// How much of the last capture shows against the one before.
    pub(super) fn weight(&self) -> f32 {
        let Some((hour, since)) = self.last else {
            return 1.;
        };
        let [length, left] = [since, self.now.hour].map(|from| hours(from, hour));
        if length > FARTHEST || left > length {
            // It is for the hour at which it was finished, or that has passed.
            return 1.;
        }
        if length > 0. {
            1. - left / length
        } else {
            1.
        }
    }
}

/// How bright the lamps of the night are. They light up within a second.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Glow {
    level: f32,
    seen: Option<Instant>,
}

impl Glow {
    pub(super) fn follow(&mut self, sky: &SkyLight, now: Instant) {
        if sky.known == 0 {
            *self = Self::default();
            return;
        }
        let step = self.seen.map_or(1., |seen| (now - seen).as_secs_f32());
        let target = f32::from(sky.night);
        self.level += (target - self.level).clamp(-step, step);
        self.seen = Some(now);
    }
}

/// A direction of the world in the axes of a lot that is turned by `yaw`.
pub(super) fn to_lot(direction: [f32; 3], yaw: f32) -> Vec3 {
    Quat::from_rotation_y(-yaw) * Vec3::from_array(direction)
}

/// What stands in the dome. The simplest shaders have no clouds.
fn bodies(dome: &SkyDome, simple: bool) -> SkyBodies {
    SkyBodies {
        sizes: dome.sizes,
        sun: dome.sun,
        halo: dome.halo,
        phase: dome.phase,
        stars: dome.stars,
        moon: dome.moon,
        turn: dome.star_turn,
        clouds: (!simple).then(|| {
            dome.clouds.map(|layer| SkyClouds {
                offset: layer.offset,
                threshold: layer.threshold,
                sharpness: layer.sharpness,
                tints: layer.tints,
            })
        }),
    }
}

/// The dome over a lot at the given origin and yaw, its sea level and whether
/// the shaders are the simplest ones.
pub(super) fn gradient(
    sky: &SkyLight,
    (origin, yaw): ([f32; 3], f32),
    sea: Option<f32>,
    simple: bool,
) -> Result<SkyGradient> {
    let [horizon, zenith] = [sky.horizon, sky.zenith];
    let colors = [horizon[0], horizon[1], zenith[0], zenith[1]];
    let mut gradient = SkyGradient::new(colors, to_lot(sky.toward_sun, yaw).to_array())?
        .with_world_dome(origin, yaw)?
        .with_bloom_weight(sky.bloom)?;
    if sky.dome.known != 0 {
        gradient = gradient.with_bodies(bodies(&sky.dome, simple))?;
    }
    match sea {
        Some(level) => gradient.with_minimum_y(level - 0.5),
        None => Ok(gradient),
    }
}

impl OpenLot {
    /// Toward the sun or the moon of the running game, in the axes of the lot.
    pub fn toward_light(&self) -> Option<[f32; 3]> {
        let [now, _] = self.weather.state.environment.sky;
        (now.known != 0).then(|| to_lot(now.toward_light, self.probe_yaw).to_array())
    }

    /// Puts the sky of the hour and its light into a view of the scene.
    pub(super) fn sky_camera(&self, camera: CameraView) -> Result<CameraView> {
        let [now, _] = self.weather.state.environment.sky;
        let Some(origin) = self.world_origin.filter(|_| now.known != 0) else {
            return Ok(camera);
        };
        let sea = self.sea.as_ref().map(|sea| sea.surface_y);
        let above = sea.is_none_or(|level| camera.eye()[1] >= level);
        let mut camera = camera
            .with_sky_gradient(gradient(
                &now,
                (origin, self.probe_yaw),
                sea,
                self.minspec_shaders,
            )?)
            .with_sun_color(now.light)
            .with_night_glow(self.weather.glow.level)
            .with_gamma_curve(GammaCurve::new(installed::daylight::DEFAULT_GAMMA)?);
        if let Some(high) = self.profile_bloom.filter(|_| above) {
            camera = camera.with_bloom(high);
        }
        Ok(camera)
    }

    /// Gives the outdoor reflection the sky of the game. The first one makes it
    /// a reflection of the hour.
    pub(super) fn follow_sky(&mut self, sky: [SkyLight; 2], day: LightDay) {
        let Some(probe) = &mut self.exterior_probe else {
            return;
        };
        if sky.iter().any(|sky| sky.known == 0) {
            return;
        }
        if probe.clock.is_none() {
            let place = (self.world_origin.unwrap_or_default(), self.probe_yaw);
            let sea = self.sea.as_ref().map(|sea| sea.surface_y);
            let simple = self.minspec_shaders;
            let result = (|| {
                let vfs = self.assets.vfs();
                let (diffuse, _) = load_default_diffuse_probe(vfs, 64, 256 * 1024)?;
                let (reference, _) = load_sky_reflection_placeholder(vfs, 256, 2 * 1024 * 1024)?;
                let target = &mut probe.target;
                target.configure_exterior_diffuse(sky[0].ambient, diffuse)?;
                let bytes = target.resident_bytes_with_capture_sky(&reference);
                self.object_gpu.reserve_scene_probe(bytes)?;
                target.configure_capture_sky(gradient(&sky[0], place, sea, simple)?, reference);
                target.set_raw_capture_color(true);
                anyhow::Ok(())
            })();
            if let Err(error) = result {
                probe.target.clear_exterior_diffuse();
                self.structure_issues
                    .push(format!("Reflection of the sky: {error:#}"));
            }
            probe.requested_at = None;
            probe.capture = None;
            probe.wait = None;
        }
        probe
            .clock
            .get_or_insert_with(ReflectionClock::default)
            .set(sky, day);
    }

    /// Loads the pictures of the sun, the moon, the stars and the clouds when
    /// the first sky has them. Later scenes share them.
    pub(super) fn load_sky_material(
        &mut self,
        gpu: (&wgpu::Device, &wgpu::Queue),
        renderer: &SceneRenderer,
    ) {
        let [now, _] = self.weather.state.environment.sky;
        if now.dome.known == 0 || self.sky_material_tried || renderer.has_sky_material() {
            return;
        }
        self.sky_material_tried = true;
        let limit = gpu.0.limits().max_texture_dimension_2d;
        let result = installed::sky_material::load(self.assets.vfs(), limit)
            .and_then(|material| renderer.upload_sky_material(gpu, &material.source()));
        if let Err(error) = result {
            self.structure_issues
                .push(format!("Pictures of the sky: {error:#}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    fn sky(hour: f32) -> SkyLight {
        SkyLight {
            known: 1,
            hour: hour.rem_euclid(24.),
            ..Default::default()
        }
    }

    #[test]
    fn a_reflection_is_taken_for_now_and_then_always_ahead_of_the_clock() {
        let mut clock = ReflectionClock::default();
        clock.set([sky(22.), sky(23.)], LightDay::default());
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(22.));
        assert!(clock.due().is_none());
        // A capture that starts over keeps its sky.
        clock.set([sky(22.05), sky(23.05)], LightDay::default());
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(22.));
        clock.arrived();
        assert_eq!(clock.weight(), 1.);
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(23.05));
        assert_eq!(clock.weight(), 1.);
        clock.arrived();
        assert_eq!(clock.weight(), 0.);
        clock.set([sky(22.55), sky(1.55)], LightDay::default());
        assert!(clock.due().is_none());
        assert!((clock.weight() - 0.5).abs() < 1e-5);
        clock.set([sky(23.1), sky(26.1)], LightDay::default());
        assert_eq!(clock.weight(), 1.);
        // Over midnight as well.
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(sky(26.1).hour));
        clock.arrived();
        clock.set([sky(24.6), sky(27.)], LightDay::default());
        assert!((clock.weight() - 0.5).abs() < 1e-3);
    }

    #[test]
    fn a_capture_that_waits_for_its_models_stays_due_until_it_ends() {
        let mut clock = ReflectionClock::default();
        clock.set([sky(12.), sky(14.)], LightDay::default());
        clock.begin();
        assert!(clock.until_due().is_zero());
        clock.arrived();
        assert!(clock.until_due().is_zero());
        clock.begin();
        clock.failed();
        assert!(!clock.until_due().is_zero());
        assert_eq!(clock.weight(), 1.);
        clock.set([sky(14.1), sky(16.)], LightDay::default());
        assert!(clock.until_due().is_zero());
    }

    #[test]
    fn a_clock_that_was_set_takes_the_reflection_of_now() {
        let mut clock = ReflectionClock::default();
        clock.set([sky(12.), sky(14.)], LightDay::default());
        clock.begin();
        clock.arrived();
        for hour in [20., 7.] {
            clock.set([sky(hour), sky(hour + 1.)], LightDay::default());
            assert_eq!(clock.due().map(|sky| sky.hour), Some(hour));
            assert_eq!(clock.weight(), 1.);
        }
        clock.set([sky(12.), sky(14.)], LightDay::default());
        clock.restart();
        assert_eq!(clock.due().map(|sky| sky.hour), Some(12.));
    }

    #[test]
    fn a_changed_scene_is_taken_for_now_without_a_jump_to_a_later_hour() {
        let mut clock = ReflectionClock::default();
        clock.set([sky(9.), sky(13.)], LightDay::default());
        clock.begin();
        clock.arrived();
        clock.begin();
        clock.arrived();
        clock.set([sky(10.), sky(14.)], LightDay::default());
        assert_eq!(clock.weight(), 0.25);
        clock.restart();
        assert!(clock.until_due().is_zero());
        assert_eq!(clock.weight(), 0.25);
        // It may wait for its models meanwhile.
        for _ in 0..2 {
            assert_eq!(clock.begin().map(|sky| sky.hour), Some(10.));
            assert_eq!(clock.weight(), 0.25);
        }
        clock.arrived();
        assert_eq!(clock.weight(), 1.);
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(14.));

        // The capture for later is on its way from the GPU when the scene
        // changes again. It comes in at its own hour, and the new one follows.
        clock.restart();
        clock.arrived();
        assert_eq!(clock.weight(), 0.);
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(10.));
        clock.arrived();
        assert_eq!(clock.weight(), 1.);
    }

    #[test]
    fn the_lamps_of_the_night_light_up_within_a_second() {
        let start = Instant::now();
        let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
        let night = SkyLight {
            night: 1,
            ..sky(22.)
        };
        let mut glow = Glow::default();
        // A game that is loaded at night has them lit.
        glow.follow(&night, at(0.));
        assert_eq!(glow.level, 1.);
        glow.follow(&sky(6.), at(0.25));
        assert_eq!(glow.level, 0.75);
        glow.follow(&sky(6.), at(2.));
        assert_eq!(glow.level, 0.);
        glow.follow(&night, at(2.5));
        assert_eq!(glow.level, 0.5);
        glow.follow(&SkyLight::default(), at(3.));
        assert_eq!(glow.level, 0.);
    }

    #[test]
    fn a_change_of_the_weather_takes_the_reflection_of_now() {
        // The light falls by 0.1 an hour, under clouds by a part of that.
        let day = |fall: f32, clouds: f32| {
            LightDay::new(|hour| [(1. - fall * (hour - 12.).abs()) * clouds, 0., 0.])
        };
        let clear = day(0.1, 1.);
        let mut clock = ReflectionClock::default();
        clock.set([sky(12.), sky(14.)], clear);
        for _ in 0..2 {
            clock.begin();
            clock.arrived();
        }
        // The light changes as it was to, or less.
        clock.set([sky(12.2), sky(14.2)], clear);
        assert!(clock.due().is_none());
        clock.set([sky(12.2), sky(14.2)], day(0.1, 0.5));
        assert!(clock.due().is_none());
        // It now falls by 0.45 until the hour of the capture, not by 0.2.
        let storm = day(0.25, 1.);
        clock.set([sky(12.2), sky(13.)], storm);
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(12.2));
        // While it runs, and once it is there, all goes on as usual.
        clock.set([sky(12.25), sky(13.05)], day(0.4, 1.));
        assert!(clock.due().is_none());
        clock.arrived();
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(13.05));
        clock.arrived();
        assert!(clock.due().is_none());
        // The night has the same light all along.
        let mut clock = ReflectionClock::default();
        let night = LightDay::new(|_| [0.14, 0.14, 0.4]);
        clock.set([sky(22.), sky(25.75)], night);
        for _ in 0..2 {
            clock.begin();
            clock.arrived();
        }
        clock.set([sky(23.33), sky(27.)], LightDay::new(|_| [0.1, 0.1, 0.3]));
        assert!(clock.due().is_none());
    }

    #[test]
    fn the_simplest_shaders_show_the_sky_without_clouds() -> Result<()> {
        let mut light = SkyLight {
            toward_sun: [0., 1., 0.],
            ..sky(12.)
        };
        let shown = |light: &SkyLight, simple| {
            gradient(light, ([0.; 3], 0.5), None, simple).map(SkyGradient::bodies)
        };
        assert_eq!(shown(&light, false)?, None);
        light.dome = SkyDome {
            known: 1,
            phase: 3,
            sizes: [0.1, 0.2, 0.3, 0.4],
            star_turn: [1., 2.],
            ..Default::default()
        };
        light.dome.clouds[1].offset = [0.25, 0.5];
        let full = shown(&light, false)?.context("no bodies")?;
        assert_eq!((full.phase, full.sizes), (3, light.dome.sizes));
        let [_, upper] = full.clouds.context("no clouds")?;
        assert_eq!(upper.offset, [0.25, 0.5]);
        let simple = shown(&light, true)?.context("no bodies")?;
        assert_eq!((simple.clouds, simple.turn), (None, [1., 2.]));
        Ok(())
    }
}
