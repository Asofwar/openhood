//! The sky of the running game: its light on the scene and the hours at which
//! the outdoor reflection is taken.
use std::time::{Duration, Instant};

use anyhow::Result;
use glam::{Quat, Vec3};
use oh_render::preview::{CameraView, GammaCurve, SkyGradient};
use oh_world::lot_weather::SkyLight;

use super::{installed, load_default_diffuse_probe, load_sky_reflection_placeholder, OpenLot};

/// A capture is at most this many hours ahead of the clock.
const FARTHEST: f32 = 4.25;
/// The last capture may be this many hours old. One that is older, or too far
/// ahead, belongs to a clock that has been set.
const OLDEST: f32 = 1.;

/// When the outdoor reflection is taken and how it changes into the next one:
/// at first for now, then always for an hour ahead, which the scene reaches as
/// the clock does.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ReflectionClock {
    now: SkyLight,
    next: SkyLight,
    /// The sky a running capture is for.
    begun: Option<SkyLight>,
    /// The hour of the last capture and that at which it was finished.
    last: Option<(f32, f32)>,
    /// The scene has changed since: the next capture is for now.
    stale: bool,
}

/// Hours from one hour of the day to the next `to`.
fn hours(from: f32, to: f32) -> f32 {
    (to - from).rem_euclid(24.)
}

impl ReflectionClock {
    fn set(&mut self, [now, next]: [SkyLight; 2]) {
        (self.now, self.next) = (now, next);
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
        (hours(self.now.hour, hour) > FARTHEST).then_some(self.now)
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
        self.begun = self.due().or(self.begun);
        self.stale = false;
        self.begun
    }

    /// The running capture is finished.
    pub(super) fn arrived(&mut self) {
        if let Some(sky) = self.begun.take() {
            self.last = Some((sky.hour, self.now.hour));
        }
    }

    /// The running capture gave nothing. The next hour tries again.
    pub(super) fn failed(&mut self) {
        if let Some(sky) = self.begun.take() {
            self.last = Some((sky.hour, sky.hour));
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

/// The dome over a lot at the given origin and yaw, and its sea level.
pub(super) fn gradient(
    sky: &SkyLight,
    (origin, yaw): ([f32; 3], f32),
    sea: Option<f32>,
) -> Result<SkyGradient> {
    let [horizon, zenith] = [sky.horizon, sky.zenith];
    let colors = [horizon[0], horizon[1], zenith[0], zenith[1]];
    let gradient = SkyGradient::new(colors, to_lot(sky.toward_sun, yaw).to_array())?
        .with_world_dome(origin, yaw)?
        .with_bloom_weight(sky.bloom)?;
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
            .with_sky_gradient(gradient(&now, (origin, self.probe_yaw), sea)?)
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
    pub(super) fn follow_sky(&mut self, sky: [SkyLight; 2]) {
        let Some(probe) = &mut self.exterior_probe else {
            return;
        };
        if sky.iter().any(|sky| sky.known == 0) {
            return;
        }
        if probe.clock.is_none() {
            let place = (self.world_origin.unwrap_or_default(), self.probe_yaw);
            let sea = self.sea.as_ref().map(|sea| sea.surface_y);
            let result = (|| {
                let vfs = self.assets.vfs();
                let (diffuse, _) = load_default_diffuse_probe(vfs, 64, 256 * 1024)?;
                let (reference, _) = load_sky_reflection_placeholder(vfs, 256, 2 * 1024 * 1024)?;
                let target = &mut probe.target;
                target.configure_exterior_diffuse(sky[0].ambient, diffuse)?;
                let bytes = target.resident_bytes_with_capture_sky(&reference);
                self.object_gpu.reserve_scene_probe(bytes)?;
                target.configure_capture_sky(gradient(&sky[0], place, sea)?, reference);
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
        }
        probe
            .clock
            .get_or_insert_with(ReflectionClock::default)
            .set(sky);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        clock.set([sky(22.), sky(23.)]);
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(22.));
        assert!(clock.due().is_none());
        // A capture that starts over keeps its sky.
        clock.set([sky(22.05), sky(23.05)]);
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(22.));
        clock.arrived();
        assert_eq!(clock.weight(), 1.);
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(23.05));
        assert_eq!(clock.weight(), 1.);
        clock.arrived();
        assert_eq!(clock.weight(), 0.);
        clock.set([sky(22.55), sky(1.55)]);
        assert!(clock.due().is_none());
        assert!((clock.weight() - 0.5).abs() < 1e-5);
        clock.set([sky(23.1), sky(26.1)]);
        assert_eq!(clock.weight(), 1.);
        // Over midnight as well.
        assert_eq!(clock.begin().map(|sky| sky.hour), Some(sky(26.1).hour));
        clock.arrived();
        clock.set([sky(24.6), sky(27.)]);
        assert!((clock.weight() - 0.5).abs() < 1e-3);
    }

    #[test]
    fn a_capture_that_waits_for_its_models_stays_due_until_it_ends() {
        let mut clock = ReflectionClock::default();
        clock.set([sky(12.), sky(14.)]);
        clock.begin();
        assert!(clock.until_due().is_zero());
        clock.arrived();
        assert!(clock.until_due().is_zero());
        clock.begin();
        clock.failed();
        assert!(!clock.until_due().is_zero());
        assert_eq!(clock.weight(), 1.);
        clock.set([sky(14.1), sky(16.)]);
        assert!(clock.until_due().is_zero());
    }

    #[test]
    fn a_clock_that_was_set_takes_the_reflection_of_now() {
        let mut clock = ReflectionClock::default();
        clock.set([sky(12.), sky(14.)]);
        clock.begin();
        clock.arrived();
        for hour in [20., 7.] {
            clock.set([sky(hour), sky(hour + 1.)]);
            assert_eq!(clock.due().map(|sky| sky.hour), Some(hour));
            assert_eq!(clock.weight(), 1.);
        }
        clock.set([sky(12.), sky(14.)]);
        clock.restart();
        assert_eq!(clock.due().map(|sky| sky.hour), Some(12.));
    }

    #[test]
    fn a_changed_scene_is_taken_for_now_without_a_jump_to_a_later_hour() {
        let mut clock = ReflectionClock::default();
        clock.set([sky(9.), sky(13.)]);
        clock.begin();
        clock.arrived();
        clock.begin();
        clock.arrived();
        clock.set([sky(10.), sky(14.)]);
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
}
