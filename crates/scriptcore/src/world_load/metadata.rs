//! The world title is a counted UTF-16 localization key, independent of the
//! save slot name, the package file name and the integer world identity.
use super::{IndexedSaveSlot, LoadRequest, WORLD_LOAD};
use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use std::{
    ffi::c_void,
    ptr,
    sync::{Arc, Mutex},
    time::Instant,
};

const NAME: Tgi = Tgi {
    type_id: 0xd9bd_0909,
    group: 0,
    instance: 1,
};

fn decode(bytes: &[u8]) -> Result<Arc<[u16]>> {
    let (size, data) = bytes
        .split_first_chunk::<4>()
        .context("missing world title length")?;
    let length = u32::from_le_bytes(*size) as usize;
    ensure!(
        length.checked_mul(2) == Some(data.len()),
        "invalid world title length"
    );
    Ok(data
        .chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
        .collect())
}

pub(crate) fn package_name(package: &Package) -> Result<Option<Arc<[u16]>>> {
    let Some(entry) = package
        .entries()
        .iter()
        .find(|e| e.tgi == NAME && e.has_stream())
    else {
        return Ok(None);
    };
    decode(&package.read(entry)?).map(Some)
}

pub(crate) fn for_save(slot: &IndexedSaveSlot) -> Result<Option<Arc<[u16]>>> {
    if let Some(name) = package_name(slot.active_world())? {
        return Ok(Some(name));
    }
    package_name(slot.installed_base()?)
}

fn current() -> Result<Option<Arc<[u16]>>> {
    let path = {
        let load = WORLD_LOAD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match load.as_ref() {
            Some(Ok(LoadRequest::InstalledWorld(path))) => Some(path.clone()),
            Some(Err(_)) => return Ok(None),
            _ => None,
        }
    };
    match path {
        Some(path) => package_name(&Package::open(&path)?),
        None => Ok(crate::save_resource_scope::world_name_key()),
    }
}

pub(crate) fn name_key() -> *mut c_void {
    let result = || -> Result<_> {
        let Some(name) = current()?.filter(|s| !s.is_empty()) else {
            return Ok(ptr::null_mut());
        };
        Ok(crate::resources::task_string(&name, 0u16)?.cast())
    };
    result().unwrap_or_else(|_| {
        crate::saved_native_reader::record_unimplemented("World_GetWorldNameKey");
        ptr::null_mut()
    })
}

fn due(last: &mut Option<Instant>, now: Instant) -> bool {
    let elapsed = now.saturating_duration_since(*last.get_or_insert(now));
    if elapsed.as_secs_f32() < crate::game_time::TICK_SECONDS {
        return false;
    }
    *last = Some(now);
    true
}

/// Service loading frames without advancing the simulation or holding any
/// reader lock during managed UI events.
pub(crate) fn load_tick() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if !crate::runtime_stats::on_frame_thread() {
        return;
    }
    let update = LAST
        .lock()
        .is_ok_and(|mut last| due(&mut last, Instant::now()));
    if update {
        crate::saved_native_reader::loading_audio();
        crate::mood::process_device_changes();
        crate::windows::advance_ui_frame();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_length_counts_utf16_units_and_empty_is_distinct_from_missing() {
        let title: Vec<_> = "Example/🌐".encode_utf16().collect();
        let mut bytes = (title.len() as u32).to_le_bytes().to_vec();
        bytes.extend(title.iter().copied().flat_map(u16::to_le_bytes));
        assert_eq!(decode(&bytes).unwrap().as_ref(), title.as_slice());
        assert!(decode(&bytes[..bytes.len() - 1]).is_err());
        assert!(decode(&[0; 4]).unwrap().is_empty());
        assert!(decode(&u32::MAX.to_le_bytes()).is_err());
    }

    #[test]
    fn loading_clock_limits_callbacks_and_does_not_replay_missed_frames() {
        use std::time::Duration;
        let now = Instant::now();
        let mut last = None;
        assert!(!due(&mut last, now));
        assert!(!due(&mut last, now + Duration::from_millis(32)));
        assert!(due(&mut last, now + Duration::from_millis(34)));
        assert!(due(&mut last, now + Duration::from_secs(3)));
        assert!(!due(&mut last, now + Duration::from_secs(3)));
    }
}
