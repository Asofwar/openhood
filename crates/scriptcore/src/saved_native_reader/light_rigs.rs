//! The renderer's automatic update switch is independent of explicit
//! object assignments and belongs to the current scene.
use super::READERS;
use oh_world::lot_lighting::light_rig_id;

pub(crate) fn enabled() -> bool {
    READERS
        .lock()
        .ok()
        .and_then(|r| r.active.as_ref().map(|s| !s.light_updates_disabled))
        .unwrap_or(true)
}

pub(crate) fn enable(enabled: bool) {
    if let Some(scene) = READERS.lock().ok().as_mut().and_then(|r| r.active.as_mut()) {
        scene.light_updates_disabled = !enabled;
    }
}

fn requested(name: Option<Vec<u16>>) -> Option<u32> {
    match name {
        None => Some(0),
        Some(units) => Some(light_rig_id(units)).filter(|&id| id != 0),
    }
}

pub(crate) fn assign(guid: u64, name: Option<Vec<u16>>) {
    let Some(key) = requested(name) else { return };
    if let Some(reader) = READERS.lock().ok().as_mut().and_then(|r| r.active.as_mut()) {
        reader.world.set_light_rig(guid, key);
    }
}

/// Called after the private frame visitor has released its reader guard.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_object_light_rig_v1(guid: u64) -> u32 {
    READERS
        .lock()
        .ok()
        .and_then(|r| r.active.as_ref()?.world.light_rig(guid))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_null_clears_the_object_assignment() {
        assert_eq!(requested(None), Some(0));
        assert_eq!(requested(Some(vec![])), Some(0x811c_9dc5));
        assert_eq!(
            requested(Some("cas".encode_utf16().collect())),
            Some(0x3a97_a3bc)
        );
    }
}
