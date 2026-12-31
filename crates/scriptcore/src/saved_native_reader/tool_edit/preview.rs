//! The edit under the pointer before it is made. The original builds the real
//! wall, floor or foundation at every step of the pointer and takes it back at
//! the next one. Here only the scene gets the changed lot: the scripts are
//! asked for the price and hear nothing of an edit that has yet to be made. See
//! docs/scriptcore/UserToolCommands.md.

use super::{gesture::Steps, Gesture};
use crate::saved_native_reader::scene_media;
use anyhow::Result;
use oh_dbpf::Package;
use std::sync::{Arc, Mutex};

struct Preview {
    steps: Steps,
    lot: u64,
    /// The lot that the edit starts from.
    base: Arc<Package>,
    /// The lot with the edit, unless the gesture would do nothing.
    edited: Option<Arc<Package>>,
    /// The levels that the edit puts below the lot.
    lift: u32,
}

static SHOWN: Mutex<Option<Preview>> = Mutex::new(None);

/// The lot that the scene draws in place of `base`, its current state.
pub(crate) fn package(lot: u64, base: &Arc<Package>) -> Option<Arc<Package>> {
    let shown = SHOWN.lock().ok()?;
    let shown = shown.as_ref()?;
    (shown.lot == lot && Arc::ptr_eq(&shown.base, base))
        .then(|| shown.edited.clone())
        .flatten()
}

/// How many layers the shown lot has below those of its current state.
pub(crate) fn lift(lot: u64) -> u32 {
    let shown = SHOWN.lock().ok();
    let shown = shown.as_ref().and_then(|shown| shown.as_ref());
    shown.map_or(0, |shown| if shown.lot == lot { shown.lift } else { 0 })
}

/// Shows `edited` in place of the current lot, with `lift` levels below it.
#[cfg(test)]
pub(crate) fn show_package(lot: u64, base: &Arc<Package>, edited: Package, lift: u32) {
    *SHOWN.lock().unwrap() = Some(Preview {
        steps: Default::default(),
        lot,
        base: base.clone(),
        edited: Some(Arc::new(edited)),
        lift,
    });
}

/// Shows what the gesture would do if it ended here. The error names why it
/// would do nothing, and the scene then shows the lot as it is.
pub(crate) fn show(gesture: &Gesture) -> Result<()> {
    let Some(lot) = super::lot() else {
        return Ok(());
    };
    let Some(base) = crate::save_resource_scope::active_package()? else {
        return Ok(());
    };
    let steps = match gesture.steps() {
        Ok(steps) => steps,
        Err(error) => {
            clear();
            return Err(error);
        }
    };
    let same = SHOWN.lock().is_ok_and(|shown| {
        shown.as_ref().is_some_and(|shown| {
            shown.lot == lot && shown.steps == steps && Arc::ptr_eq(&shown.base, &base)
        })
    });
    if same {
        return Ok(());
    }
    let begin = std::time::Instant::now();
    let staged = gesture.staged();
    let price = match &staged {
        Ok(Some((_, price))) => Some(*price),
        _ => None,
    };
    let lift = match &staged {
        Ok(Some((change, _))) => change.added_levels(),
        _ => 0,
    };
    let (edited, result) = match staged
        .and_then(|staged| staged.map(|(change, _)| change.staged(&base)).transpose())
    {
        Ok(edited) => (edited, Ok(())),
        Err(error) => (None, Err(error)),
    };
    let visible = edited.is_some();
    let Ok(mut shown) = SHOWN.lock() else {
        return result;
    };
    let before = shown.replace(Preview {
        steps,
        lot,
        base,
        edited,
        lift,
    });
    drop(shown);
    if before.as_ref().map_or(0, |before| before.lift) != lift {
        crate::design::swap::finishes_moved();
    }
    if visible || before.is_some_and(|before| before.edited.is_some()) {
        scene_media::redraw(lot);
    }
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        // The original writes the price at the pointer with the effect
        // `itemCostCursor`, whose text no effect of the scene can show yet.
        eprintln!(
            "BUILD_PREVIEW tool={} steps={steps:?} shown={visible} price={price:?} label=undrawn ms={}",
            gesture.tool,
            begin.elapsed().as_millis()
        );
    }
    result
}

/// Takes the edit back, at the end of a gesture or when the tool is put away.
pub(crate) fn clear() {
    let shown = SHOWN.lock().ok().and_then(|mut shown| shown.take());
    if let Some(shown) = shown.filter(|shown| shown.edited.is_some()) {
        if shown.lift != 0 {
            crate::design::swap::finishes_moved();
        }
        scene_media::redraw(shown.lot);
    }
}
