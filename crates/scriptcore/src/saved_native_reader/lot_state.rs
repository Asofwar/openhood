//! Per-lot changes made after loading. State dies with its saved world.
use super::READERS;

#[derive(Default)]
pub(super) struct Lot {
    dark: bool,
}

fn change(id: u64, f: impl FnOnce(&mut Lot)) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut().filter(|r| r.lot_ids.contains(&id)) {
        f(reader.lot_state.entry(id).or_default());
    }
}

fn read<T: Default>(id: u64, f: impl FnOnce(&Lot) -> T) -> T {
    READERS
        .lock()
        .ok()
        .and_then(|r| {
            let reader = r.active.as_ref()?;
            reader.lot_state.get(&id).map(f)
        })
        .unwrap_or_default()
}

pub(crate) fn set_dark(id: u64, enabled: bool) {
    change(id, |lot| lot.dark = enabled);
}

/// Both the scene worker and the script query read the same flag.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_dark_lot_v1(id: u64) -> i8 {
    i8::from(read(id, |lot| lot.dark))
}
