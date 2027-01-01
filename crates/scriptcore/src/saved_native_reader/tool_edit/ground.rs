//! The ground under a held brush. The original changes it step by step while
//! the button is down and takes the whole stroke back with one undo. Here the
//! scene alone gets the changed ground: the package, the scripts and the
//! history hear of it once, when the button is released. See
//! docs/scriptcore/UserToolCommands.md.

use super::history;
use crate::{
    save_resource_scope,
    saved_native_reader::{
        lot_terrain::tools::{Painted, Stroke, TerrainChange},
        scene_media, Reader, READERS,
    },
};
use anyhow::{Context, Result};
use oh_dbpf::Package;
use std::sync::{Arc, Mutex};

struct Shown {
    lot: u64,
    /// The lot that the stroke starts from.
    base: Arc<Package>,
    /// The lot with every step so far.
    edited: Arc<Package>,
    change: TerrainChange,
    /// Whether the scene has read the lot again for a step.
    redrawn: bool,
}

/// Locked after the reader, never before it.
static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

fn take() -> Option<Shown> {
    SHOWN.lock().ok()?.take()
}

/// The lot with the stroke, in place of `base`, its current state.
pub(crate) fn package(lot: u64, base: &Arc<Package>) -> Option<Arc<Package>> {
    let shown = SHOWN.lock().ok()?;
    let shown = shown.as_ref()?;
    (shown.lot == lot && Arc::ptr_eq(&shown.base, base)).then(|| shown.edited.clone())
}

/// The stroke on the current state of the lot, which may have changed below it.
fn resume(reader: &mut Reader, lot: u64, base: &Arc<Package>) -> Option<Shown> {
    let mut shown = take()?;
    if shown.lot == lot {
        if Arc::ptr_eq(&shown.base, base) {
            return Some(shown);
        }
        if let Ok(edited) = shown.change.staged(base) {
            shown.base = base.clone();
            shown.edited = Arc::new(edited);
            // The scene may have read the lot without the stroke since then.
            if shown.redrawn {
                scene_media::show_anew(reader, lot);
            }
            return Some(shown);
        }
    }
    hide(reader, &shown);
    None
}

fn hide(reader: &mut Reader, shown: &Shown) {
    if let Ok(Some(package)) = save_resource_scope::active_package() {
        // A lot that is gone has nothing to show.
        let _ = shown.change.show(reader, &package);
    }
    if shown.redrawn {
        scene_media::show_anew(reader, shown.lot);
    }
}

/// Shows one more step of a stroke that shapes the ground.
pub(crate) fn sculpt(lot: u64, stroke: Stroke<'_>) -> Result<()> {
    step(lot, |reader, base, shown| {
        let from = shown.as_ref().map_or(base, |shown| &shown.edited);
        let Some(next) =
            TerrainChange::prepare(reader, from, lot, stroke, &mut Painted::default())?
        else {
            return Ok(());
        };
        let edited = Arc::new(next.staged(from)?);
        let redraw = next.at_water(from, &edited)?;
        next.show(reader, &edited)?;
        if redraw {
            scene_media::show_anew(reader, lot);
        }
        let (change, redrawn) = match shown.take() {
            Some(before) => (before.change.then(next), redraw || before.redrawn),
            None => (next, redraw),
        };
        *shown = Some(Shown {
            lot,
            base: base.clone(),
            edited,
            change,
            redrawn,
        });
        Ok(())
    })
}

/// Shows the whole stroke of paint so far. `painted` has the part of its trail
/// that an earlier step has covered.
pub(crate) fn paint(lot: u64, stroke: Stroke<'_>, painted: &mut Painted) -> Result<()> {
    step(lot, |reader, base, shown| {
        if shown.is_some() && painted.covers(&stroke) {
            return Ok(());
        }
        let change = TerrainChange::prepare(reader, base, lot, stroke, painted)?;
        let Some(change) = change else {
            if let Some(before) = shown.take() {
                hide(reader, &before);
            }
            return Ok(());
        };
        let edited = Arc::new(change.staged(base)?);
        scene_media::show_anew(reader, lot);
        *shown = Some(Shown {
            lot,
            base: base.clone(),
            edited,
            change,
            redrawn: true,
        });
        Ok(())
    })
}

fn step(
    lot: u64,
    next: impl FnOnce(&mut Reader, &Arc<Package>, &mut Option<Shown>) -> Result<()>,
) -> Result<()> {
    let begin = std::time::Instant::now();
    let mut readers = READERS.lock().ok().context("reader unavailable")?;
    let reader = readers.active.as_mut().context("missing reader")?;
    let base = save_resource_scope::active_package()?.context("no active lot package")?;
    let mut shown = resume(reader, lot, &base);
    // A step that fails leaves the steps before it.
    let result = next(reader, &base, &mut shown);
    let visible = shown.is_some();
    *SHOWN.lock().ok().context("stroke unavailable")? = shown;
    drop(readers);
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        let ms = begin.elapsed().as_secs_f32() * 1000.;
        eprintln!("GROUND_STEP lot={lot:016X} shown={visible} ms={ms:.2}");
    }
    result
}

/// Makes the stroke an edit of the lot with one undo. Returns whether the
/// ground changed.
pub(crate) fn finish() -> bool {
    history::update(|reader, effects| {
        let Some(mut shown) = take() else {
            return false;
        };
        match history::push_terrain(reader, effects, shown.change) {
            Ok(()) => true,
            Err(change) => {
                shown.change = change;
                hide(reader, &shown);
                false
            }
        }
    })
}

/// Drops the stroke and shows the ground as it is.
pub(crate) fn clear() {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let shown = take();
    if let (Some(reader), Some(shown)) = (readers.active.as_mut(), shown) {
        hide(reader, &shown);
    }
}
