//! Generation owns its request and completion channel. Only the waiting
//! managed caller may dereference its callback, after regaining a permit.
use super::{
    painter::{self, Picture},
    portraits::Shot,
    preparation::{self, Request},
};
use crate::{resources, save_resource_scope as scope, tasks, thumbnail_frame::PortraitV1, windows};
use oh_dbpf::{Package, Tgi};
use std::{
    ffi::c_void,
    sync::{mpsc, Arc},
};

pub(super) fn submit(
    entry: &'static str,
    callback: *mut c_void,
    start: impl FnOnce(mpsc::Sender<bool>) -> Option<()>,
) {
    let task = tasks::oh_task_current();
    let (send, receive) = mpsc::channel();
    let queued = super::is_active() && start(send).is_some();
    if callback.is_null() {
        return;
    }
    let ready = queued
        && loop {
            match receive.try_recv() {
                Ok(result) => break result,
                Err(mpsc::TryRecvError::Disconnected) => break false,
                Err(mpsc::TryRecvError::Empty) => {
                    if task == 0 {
                        break false;
                    }
                    if tasks::oh_task_yield_pass() == 0 {
                        return;
                    }
                }
            }
        };
    windows::scene::deliver_result(callback, task, ready, entry);
}

pub(crate) struct Sim {
    pub outfit: [u8; 16],
    pub group: u32,
    pub sizes: u32,
    pub technique: u8,
    pub invalidate: bool,
    pub age_gender: u32,
}

struct Target {
    key: Tgi,
    revision: u64,
    frame: PortraitV1,
}

impl Target {
    fn publish(self, owner: &Arc<Package>, picture: Picture) -> bool {
        picture.is_some_and(|png| scope::publish_thumbnail(owner, self.key, self.revision, png))
    }
}

impl Sim {
    pub(crate) fn generate(self, callback: *mut c_void) {
        // Outside a task the caller cannot wait for a later step.
        let at_once = !callback.is_null() && tasks::oh_task_current() == 0;
        submit(
            "ThumbnailManager_GenerateHouseholdSimThumbnail",
            callback,
            |send| {
                let owner = scope::active_package().ok()??;
                let outfit = resources::managed_key(self.outfit);
                let bytes = resources::with_outfit(outfit, |data| Ok(data.to_vec())).ok()?;
                let age_gender = if self.age_gender != 0 {
                    self.age_gender
                } else {
                    oh_formats::sim_presets::parse_simo(&bytes)
                        .ok()?
                        .appearance
                        .age_gender_species()
                };
                let mut targets = Vec::new();
                let mut requests = Vec::new();
                // Mask bits select explicit destinations computed from the
                // source and group. The separate cache ID is used on invalidation.
                windows::process_thumbnails();
                for size in (0..4).filter(|n| self.sizes & (1 << n) != 0) {
                    let index = self.group as i32;
                    let (key, extent) =
                        windows::portrait_target(outfit, index, size, 0, self.technique.into(), 0)?;
                    if self.invalidate {
                        scope::invalidate_images(&owner, &[key], false)
                    } else if windows::image_exists(key) {
                        continue;
                    }
                    let revision = scope::thumbnail_revision(&owner, key)?;
                    let frame = PortraitV1 {
                        outfit: outfit.into(),
                        age_gender,
                        index,
                        technique: self.technique,
                        extent,
                        ..Default::default()
                    };
                    targets.push(Target {
                        key,
                        revision,
                        frame,
                    });
                    requests.push(Request::outfit(outfit, index, size));
                }
                if targets.is_empty() {
                    let _ = send.send(self.sizes & 15 != 0);
                    return Some(());
                }
                preparation::submit(requests, move |scenes| {
                    let bytes: Arc<[u8]> = bytes.into();
                    let shots: Vec<_> = targets
                        .iter()
                        .zip(&scenes)
                        .map(|(target, scene)| Shot::new(target.frame, Arc::clone(&bytes), scene))
                        .collect();
                    let finish = move |pictures: Vec<Picture>| {
                        let mut ok = targets.len() == pictures.len();
                        for (target, picture) in targets.into_iter().zip(pictures) {
                            ok &= target.publish(&owner, picture);
                        }
                        let _ = send.send(ok);
                    };
                    if at_once {
                        finish(shots.iter().map(Shot::paint).collect())
                    } else {
                        painter::submit(false, shots, finish)
                    }
                });
                Some(())
            },
        );
    }
}
