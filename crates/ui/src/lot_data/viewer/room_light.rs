//! Room light of an open lot, solved on a thread of its own.
//!
//! The frames keep the light they have until the new one of all rooms is
//! complete, so no step of the solver is ever visible.

use std::ops::{Deref, DerefMut};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use anyhow::{bail, Result};
use oh_world::lot_lighting_job::LotLightingJob;

pub(super) struct RoomLight {
    /// The light on screen, with the changes that are still to be solved.
    shown: LotLightingJob,
    solving: Option<Receiver<LotLightingJob>>,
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
            solving: None,
        }
    }

    /// Takes a finished light and starts on the changes since. The light of
    /// the lot on screen keeps the normal priority.
    pub(super) fn advance(&mut self, watched: bool) -> Result<()> {
        if let Some(solving) = &self.solving {
            match solving.try_recv() {
                Ok(solved) => self.shown.adopt(solved),
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => bail!("the solver of the room light died"),
            }
            self.solving = None;
        }
        if self.shown.settled() {
            return Ok(());
        }
        let mut job = self.shown.clone();
        let (sender, solving) = mpsc::channel();
        std::thread::Builder::new()
            .name("room-light".to_owned())
            .spawn(move || {
                if watched {
                    job.settle();
                } else {
                    oh_assets::background::share(false, || job.settle());
                }
                // Nobody listens when the lot was closed.
                let _ = sender.send(job);
            })?;
        self.solving = Some(solving);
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
    fn a_solver_that_died_is_an_error_and_not_a_wait_without_an_end() {
        let mut light = RoomLight::new(room());
        light.solving = Some(mpsc::channel().1);
        assert!(light.advance(true).is_err());
    }
}
