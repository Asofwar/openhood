//! A managed delegate is borrowed for one P/Invoke. Keep a rooted token while
//! its model is loading and return that token on the simulator thread.

use std::{
    ffi::c_void,
    num::NonZeroUsize,
    sync::{Mutex, OnceLock, PoisonError},
};

use anyhow::{Context, Result};

type Retain = extern "system" fn(*mut c_void) -> usize;
type Finish = extern "system" fn(usize, u64, i32) -> i32;
static BRIDGE: OnceLock<(Retain, Finish)> = OnceLock::new();

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_cas_enable_swaps(retain: Option<Retain>, finish: Option<Finish>) -> i32 {
    let (Some(retain), Some(finish)) = (retain, finish) else {
        return 0;
    };
    i32::from(BRIDGE.set((retain, finish)).is_ok())
}

struct Notice {
    token: NonZeroUsize,
    target: Option<(u32, u64)>,
}
static NOTICES: Mutex<Vec<Notice>> = Mutex::new(Vec::new());

pub(crate) struct Callback(Option<NonZeroUsize>);

impl Callback {
    pub(crate) fn retain(raw: *mut c_void) -> Result<Option<Self>> {
        if raw.is_null() {
            return Ok(None);
        }
        let (retain, _) = BRIDGE
            .get()
            .context("model callback bridge is unavailable")?;
        let token = NonZeroUsize::new(retain(raw)).context("cannot retain model callback")?;
        Ok(Some(Self(Some(token))))
    }
    pub(crate) fn ready(mut self, owner: u32, guid: u64) {
        self.enqueue(Some((owner, guid)));
    }
    fn enqueue(&mut self, target: Option<(u32, u64)>) {
        if let Some(token) = self.0.take() {
            NOTICES
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Notice { token, target });
        }
    }
}

impl Drop for Callback {
    fn drop(&mut self) {
        self.enqueue(None);
    }
}

pub(crate) fn dispatch() {
    let Some((_, finish)) = BRIDGE.get() else {
        return;
    };
    let notices = std::mem::take(&mut *NOTICES.lock().unwrap_or_else(PoisonError::into_inner));
    for notice in notices {
        let target = notice.target.filter(|(owner, _)| {
            super::MODELS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .is_some_and(|models| models.owner == *owner)
        });
        let guid = target.map_or(0, |(_, guid)| guid);
        let status = finish(notice.token.get(), guid, i32::from(target.is_some()));
        if !crate::callback::ran(status) {
            crate::saved_native_reader::record_unimplemented(
                "CASUtils_SetOutfitInGameObjectDelayedImpl",
            );
        }
    }
}
