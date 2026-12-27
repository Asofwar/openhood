//! Room light of an open lot, solved on a thread of its own.
//!
//! The frames keep the light they have until the new one of all rooms is
//! complete, so no step of the solver is ever visible.

use std::ops::{Deref, DerefMut};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use oh_world::lot_lighting_job::LotLightingJob;
use oh_world::lot_lighting_lights::{LightingSun, WindowSteps};

/// The pause after a thread that did not start: every attempt copies the light.
const RETRY: Duration = Duration::from_secs(1);

type Solve = Box<dyn FnOnce() + Send>;

pub(super) struct RoomLight {
    /// The light on screen, with the changes that are still to be solved.
    shown: LotLightingJob,
    /// The daylight that `shown` has. It goes with the job, so that a new one
    /// takes the light of the hour in its first frame.
    windows: WindowSteps,
    solving: Option<(Receiver<LotLightingJob>, JoinHandle<()>)>,
    /// When the last thread did not start, which is told once.
    refused: Option<Instant>,
}

impl Deref for RoomLight {
    type Target = LotLightingJob;
    fn deref(&self) -> &LotLightingJob {
        &self.shown
    }
}

impl DerefMut for RoomLight {
    fn deref_mut(&mut self) -> &mut LotLightingJob {
        &mut self.shown
    }
}

impl RoomLight {
    pub(super) fn new(shown: LotLightingJob) -> Self {
        Self {
            shown,
            windows: WindowSteps::default(),
            solving: None,
            refused: None,
        }
    }

    /// Gives the windows the light of the hour once it has visibly changed.
    /// Runs once in a frame.
    pub(super) fn follow_sun(&mut self, sun: &LightingSun) {
        if self.windows.take(sun) {
            self.shown
                .set_window_daylight(sun.direction, sun.color, sun.sky);
        }
    }

    /// Whether the windows ever took the light of an hour.
    pub(super) fn follows_sun(&self) -> bool {
        self.windows.started()
    }

    /// Takes a finished light and starts on the changes since. Runs once in a
    /// frame. The light of the lot on screen keeps the normal priority.
    pub(super) fn advance(&mut self, watched: bool) -> Result<()> {
        self.advance_with(watched, |solve| {
            std::thread::Builder::new()
                .name("room-light".to_owned())
                .spawn(solve)
        })
    }

    fn advance_with(
        &mut self,
        watched: bool,
        start: impl FnOnce(Solve) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<()> {
        self.shown.rest();
        if let Some((solving, thread)) = &self.solving {
            match solving.try_recv() {
                Ok(solved) => self.shown.adopt(solved),
                Err(TryRecvError::Empty) => {
                    // The lot may have come on screen since the start. The
                    // thread lowers itself only once it runs, so repeat this.
                    if watched {
                        oh_assets::background::raise(thread);
                    }
                    return Ok(());
                }
                Err(TryRecvError::Disconnected) => bail!("the solver of the room light died"),
            }
            self.solving = None;
        }
        if self.refused.is_some_and(|at| at.elapsed() < RETRY) {
            return Ok(());
        }
        let Some(mut job) = self.shown.work() else {
            return Ok(());
        };
        let (sender, solving) = mpsc::channel();
        let started = start(Box::new(move || {
            if watched {
                job.settle();
            } else {
                oh_assets::background::share(false, || job.settle());
            }
            // Nobody listens when the lot was closed.
            let _ = sender.send(job);
        }));
        // The system may be short of threads for a moment: the light stays as
        // it is, and a later frame tries again.
        match started {
            Ok(thread) => {
                self.solving = Some((solving, thread));
                self.refused = None;
            }
            Err(error) => {
                if self.refused.replace(Instant::now()).is_none() {
                    eprintln!("Room light waits for a thread: {error}");
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_world::lot_lighting::{LightingCell, GLOBAL_DETAIL};
    use oh_world::lot_lighting_job::LevelInput;
    use std::collections::{BTreeMap, BTreeSet};
    use std::time::{Duration, Instant};

    fn room() -> LotLightingJob {
        let cell = LightingCell {
            rooms: [3; 4],
            masks: [0; 7],
            height: 0.,
        };
        let input = LevelInput {
            level: 0,
            size: [2, 2],
            cells: vec![Some(cell); 4],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0.; 3]],
            origin_y: 0.,
            lights: BTreeMap::new(),
            occluders: Vec::new(),
            clusters: BTreeMap::new(),
        };
        LotLightingJob::new(vec![input], &BTreeSet::new(), 0, true, GLOBAL_DETAIL)
    }

    /// Draws until the light is settled and lists what the frames showed.
    fn shown(light: &mut RoomLight) -> Vec<(Option<usize>, Option<[f32; 3]>)> {
        let begin = Instant::now();
        let mut seen = Vec::new();
        loop {
            let now = (light.applied_detail(0, 3), light.room_ambient(0, 3));
            if seen.last() != Some(&now) {
                seen.push(now);
            }
            if light.settled() {
                return seen;
            }
            assert!(begin.elapsed() < Duration::from_secs(10));
            light.advance(true).unwrap();
            std::thread::yield_now();
        }
    }

    #[test]
    fn frames_show_the_old_light_until_the_new_one_is_complete() {
        let mut light = RoomLight::new(room());
        let seen = shown(&mut light);
        assert_eq!(
            seen.iter().map(|now| now.0).collect::<Vec<_>>(),
            [None, Some(2)]
        );
        light.set_dark_lot(true);
        let dark = shown(&mut light);
        assert_eq!(dark.len(), 2);
        assert_eq!(dark[0], seen[1]);
        assert_ne!(dark[1].1, seen[1].1);
    }

    #[test]
    fn a_thread_that_does_not_start_costs_no_light() {
        let mut light = RoomLight::new(room());
        shown(&mut light);
        let old = light.room_ambient(0, 3);
        light.set_dark_lot(true);
        let mut tries = 0;
        for _ in 0..5 {
            light
                .advance_with(true, |_| {
                    tries += 1;
                    Err(std::io::ErrorKind::WouldBlock.into())
                })
                .unwrap();
            assert_eq!(light.room_ambient(0, 3), old);
            assert!(!light.settled());
        }
        assert_eq!(tries, 1, "every attempt copies the light");
        light.refused = Instant::now().checked_sub(RETRY);
        assert_ne!(shown(&mut light).last().unwrap().1, old);
    }

    #[test]
    fn a_solver_that_died_is_an_error_and_not_a_wait_without_an_end() {
        let mut light = RoomLight::new(room());
        light.solving = Some((mpsc::channel().1, std::thread::spawn(|| ())));
        assert!(light.advance(true).is_err());
    }
}
