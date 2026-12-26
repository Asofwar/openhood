//! Follows the edits of an open lot. The frames keep the old building until a
//! thread has made the new one, so an edit holds up neither them nor the scripts.

use super::{lot_edits, lot_loader::Loader, LiveSceneSources, LotState, SavedSceneRenderer};
use anyhow::{Context, Result};
use oh_render::preview::wgpu;
use oh_ui::lot_data::viewer::{LiveSurfaces, OpenLot, Rebuilt};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The next rebuild starts when the running one is shown, so a player who
/// builds without a pause still sees every step.
#[derive(Default)]
pub(super) struct Rebuilds {
    loader: Loader<LotState, (Rebuilt, Duration)>,
    /// When the edit was seen that the running rebuild shows.
    since: Option<Instant>,
    /// Lots with an edit that only a new opening can show.
    whole: BTreeSet<u64>,
}

/// What a frame has to do about an edited lot.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Next {
    /// The picture is up to date.
    Rest,
    /// The running rebuild or opening comes first.
    Wait,
    Rebuild,
    Open,
}

fn next<K: PartialEq>(shown: &K, wanted: &K, busy: bool, whole: bool) -> Next {
    match () {
        () if shown == wanted => Next::Rest,
        () if busy => Next::Wait,
        () if whole => Next::Open,
        () => Next::Rebuild,
    }
}

impl Rebuilds {
    pub(super) fn withdraw(&mut self, lot: u64) {
        self.loader.withdraw(lot);
        self.whole.remove(&lot);
    }

    /// The lot has been opened anew. Later edits go on from there.
    pub(super) fn opened(&mut self, lot: u64) {
        self.whole.remove(&lot);
    }
}

impl LiveSceneSources {
    /// The live openings and finishes of a lot, with the composed designs that
    /// its surfaces have not shown yet.
    fn live_surfaces(&self, lot: &OpenLot, id: u64) -> Result<LiveSurfaces> {
        let openings = super::lot_build::read(self.build, id, 0)?;
        let (revision, finishes) = self.materials.surfaces(id, 0);
        let mut live = LiveSurfaces {
            openings,
            revision,
            finishes,
            ..Default::default()
        };
        let designs: BTreeSet<_> = (live.finishes.iter()).map(|row| row.diffuse).collect();
        for key in designs {
            if key.type_id != 0 && lot.lacks_finish(key) {
                if let Some(image) = self.materials.design_image(key)? {
                    live.images.insert(key, image);
                }
            }
        }
        Ok(live)
    }
}

impl SavedSceneRenderer {
    /// Shows a finished rebuild and starts the next one if `lot` has been
    /// edited since. The scripts wait for this call, which reads their state.
    pub(super) fn follow_edit(
        &mut self,
        lot_id: u64,
        wanted: LotState,
        sources: Option<LiveSceneSources>,
    ) -> Result<()> {
        let mut rebuilds = std::mem::take(&mut self.rebuilds);
        let result = self.advance_rebuild(&mut rebuilds, lot_id, wanted, sources);
        self.rebuilds = rebuilds;
        result
    }

    fn advance_rebuild(
        &mut self,
        rebuilds: &mut Rebuilds,
        lot_id: u64,
        wanted: LotState,
        sources: Option<LiveSceneSources>,
    ) -> Result<()> {
        let (shown, ..) = self.lots.get(&lot_id).context("the edited lot is closed")?;
        let whole = rebuilds.whole.contains(&lot_id);
        let busy = if whole {
            // An edit that came later does not start the opening again.
            self.loader.loads(lot_id)
        } else {
            rebuilds.loader.busy()
        };
        match next(shown, &wanted, busy, whole) {
            Next::Rest => {
                rebuilds.whole.remove(&lot_id);
            }
            Next::Wait => {}
            Next::Open => return self.loader.want(lot_id, wanted),
            Next::Rebuild => {
                rebuilds.since = Some(Instant::now());
                if let Err(error) = rebuilds.loader.want(lot_id, wanted) {
                    eprintln!("Lot {lot_id:016X} is opened again, not rebuilt: {error:#}");
                    rebuilds.whole.insert(lot_id);
                    return Ok(());
                }
            }
        }
        let rebuilt = rebuilds.loader.advance(|lot, _| {
            let started = Instant::now();
            let sources = sources.context("an edit without a live world")?;
            let edits = lot_edits::read(sources.lot_edits, lot)?;
            let (_, open, _) = self
                .lots
                .get_mut(&lot)
                .context("the edited lot is closed")?;
            let live = sources.live_surfaces(open, lot)?;
            let job = open.rebuild().context("the lot has no streams")?;
            let (device, queue) = (self.device.clone(), self.queue.clone());
            let preview = Arc::clone(&self.preview);
            let held = started.elapsed();
            Ok(Box::new(move |stop| {
                let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let rebuilt = job.run(edits, live, (&device, &queue), &preview, stop);
                if let Some(error) = pollster::block_on(validation.pop()) {
                    return Err(error).context("validate the GPU work of the rebuilt lot");
                }
                Ok((rebuilt?, held))
            }))
        });
        let Some((lot, state, (rebuilt, read))) = rebuilt else {
            return Ok(());
        };
        let started = Instant::now();
        let Some((shown, open, _)) = self.lots.get_mut(&lot) else {
            return Ok(());
        };
        match rebuilt {
            Rebuilt::Building(building) => {
                open.install(&self.device, *building)?;
                *shown = state;
                eprintln!(
                    "LOT_REBUILT lot={lot:016X} after_ms={} read_ms={} install_ms={}",
                    rebuilds.since.map_or(0, |at| at.elapsed().as_millis()),
                    read.as_millis(),
                    started.elapsed().as_millis(),
                );
            }
            Rebuilt::Whole(reason) => {
                eprintln!("Lot {lot:016X} is opened again, not rebuilt: {reason}");
                rebuilds.whole.insert(lot);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_waits_for_the_running_rebuild_and_no_longer() {
        assert_eq!(next(&1, &1, false, false), Next::Rest);
        assert_eq!(next(&1, &2, false, false), Next::Rebuild);
        // A second edit does not restart the work on the first one.
        assert_eq!(next(&1, &3, true, false), Next::Wait);
        assert_eq!(next(&2, &3, false, false), Next::Rebuild);
        assert_eq!(next(&2, &3, false, true), Next::Open);
        assert_eq!(next(&3, &3, true, true), Next::Rest);
    }

    /// Edits that come faster than the lot opens must not keep it from
    /// opening.
    #[test]
    fn an_edit_does_not_start_a_running_opening_again() {
        let mut loader = Loader::<u8, u8>::default();
        let (finish, told) = std::sync::mpsc::channel::<()>();
        let mut told = Some(told);
        let mut begun = 0;
        let mut opened = None;
        let begin = Instant::now();
        for frame in 0.. {
            // Every frame finds another edit.
            let wanted = 2 + (frame % 200) as u8;
            if next(&1, &wanted, loader.loads(5), true) == Next::Open {
                loader.want(5, wanted).unwrap();
            }
            opened = loader.advance(|_, state| {
                begun += 1;
                let told = told.take().context("begun again")?;
                Ok(Box::new(move |stop| {
                    let _ = told.recv();
                    let stopped = stop.load(std::sync::atomic::Ordering::Relaxed);
                    anyhow::ensure!(!stopped, "stopped");
                    Ok(state)
                }))
            });
            if frame == 20 {
                finish.send(()).unwrap();
            }
            if opened.is_some() {
                break;
            }
            assert!(begin.elapsed() < Duration::from_secs(20), "never opened");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!((opened, begun), (Some((5, 2, 2)), 1));
    }
}
