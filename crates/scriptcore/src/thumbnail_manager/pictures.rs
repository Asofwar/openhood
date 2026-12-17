//! Script-prepared photographs and posed sculptures. The initiating task
//! owns the delegate and publishes only after its worker permit is restored.
mod booth;
#[cfg(test)]
mod tests;

use super::{
    group_portrait,
    preparation::{self, Request, Scene},
    statue,
};
use crate::{
    photo_capture, photo_resource, resources, save_resource_scope as scope, sim_frame::SimSampleV1,
    tasks, windows,
};
use oh_dbpf::Tgi;
use oh_formats::types;
use std::{ffi::c_void, sync::mpsc};

/// The values are the SimIFace PrepareType tags. Stitching needs no scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Picture {
    Prom = 5,
    Booth = 6,
    Object = 7,
    SelfPhoto = 8,
    Sculpture = 9,
    Arena = 10,
}

struct Output {
    resource: Vec<u8>,
    images: Vec<(Tgi, Vec<u8>)>,
}

impl Picture {
    fn entry(self) -> &'static str {
        match self {
            Self::Prom => "ThumbnailManager_GeneratePromPicture",
            Self::Booth => "ThumbnailManager_GeneratePhotoBoothPicture",
            Self::Object => "ThumbnailManager_GenerateThumbnailForSimsUsingObject",
            Self::SelfPhoto => "ThumbnailManager_GenerateSelfPhotoPicture",
            Self::Sculpture => "ThumbnailManager_GenerateSculpture",
            Self::Arena => "ThumbnailManager_GenerateServoBotArenaPicture",
        }
    }

    fn source(self, instance: u64) -> Tgi {
        let group = match self {
            Self::Prom => 0x0272_2299,
            Self::Booth => 0x0276_a838,
            Self::Object => 0x024b_9fca,
            Self::SelfPhoto => 0x0e99_28a8,
            Self::Sculpture => 0x02c3_bdf7,
            Self::Arena => 0x0233_c64c,
        };
        Tgi {
            type_id: if self == Self::Sculpture {
                types::MODL
            } else {
                types::DDS
            },
            group,
            instance,
        }
    }

    fn request(self, first: u64, second: u64, mask: u32) -> Option<Request> {
        let sizes = mask & 15;
        if sizes == 0 {
            return None;
        }
        Some(Request {
            template: first,
            target: second,
            index: 0,
            values: [0; 3],
            size: sizes.trailing_zeros() as i32,
            kind: self as u32,
        })
    }

    fn draw(self, scene: &Scene, source: Tgi, mask: u32) -> Option<Output> {
        let mut images = Vec::new();
        let mut primary = None;
        for size in (0..4).filter(|n| mask & (1 << n) != 0) {
            let (image, extent) = windows::portrait_target(source, 0, size, 0, 0, 0)?;
            let frame = group_portrait::capture(scene, extent, self as u32)?;
            primary = Some((extent, frame.pixels));
            images.push((image, frame.png));
        }
        let (extent, pixels) = primary?;
        let resource = match self {
            Self::Booth | Self::SelfPhoto => booth::single(&pixels, extent)?,
            Self::Sculpture => {
                let sample = scene
                    .poses
                    .first()
                    .filter(|pose| pose.type_id == types::CLIP)
                    .map(|pose| SimSampleV1 {
                        clip_instance: pose.instance,
                        clip_group: pose.group,
                        weight: 1.,
                        ..Default::default()
                    });
                statue::capture(
                    scene.models.first()?,
                    scene.rigs.first().copied().filter(|rig| rig.type_id != 0),
                    sample.as_slice(),
                    &[],
                    &[],
                )?
            }
            _ => photo_resource::encode_bc1(&pixels, extent).ok()?,
        };
        Some(Output { resource, images })
    }

    pub(crate) fn generate(self, first: u64, second: u64, mask: u32, callback: *mut c_void) -> i8 {
        run(self.entry(), callback, &[], |caller| {
            let request = self.request(first, second, mask)?;
            let key = self.source(photo_resource::counter().ok()?);
            // One managed preparation selects the poses for every requested
            // size. Asking again for each size could select a different pose.
            let scene = prepare(request, caller)?;
            let output = outside(caller, || self.draw(&scene, key, mask))?;
            Some((key, output))
        })
    }
}

pub(crate) fn sculpture(raw: [u8; 16], callback: *mut c_void) -> i8 {
    // The managed sculpture helper uses a task ID as the instance and leaves
    // type and group zero. It owns the outfit and pose until this call returns.
    let key = resources::managed_key(raw);
    run(Picture::Sculpture.entry(), callback, &[], |caller| {
        let mut request = Picture::Sculpture.request(key.type_id.into(), key.instance, 1)?;
        request.values[0] = key.group;
        let source = Picture::Sculpture.source(photo_resource::counter().ok()?);
        let scene = prepare(request, caller)?;
        let output = outside(caller, || Picture::Sculpture.draw(&scene, source, 1))?;
        Some((source, output))
    })
}

pub(crate) fn stitch(raw: [[u8; 16]; 4], mask: u32, callback: *mut c_void) {
    let inputs = raw.map(resources::managed_key);
    run(
        "ThumbnailManager_StitchPhotoboothPictures",
        callback,
        &inputs,
        |caller| {
            let source = Tgi {
                type_id: types::DDS,
                group: 0x02bd_69a0,
                instance: photo_resource::counter().ok()?,
            };
            let output = outside(caller, || booth::assemble(source, inputs, mask))?;
            Some((source, output))
        },
    );
}

fn outside<T>(caller: u64, work: impl FnOnce() -> Option<T>) -> Option<T> {
    if caller == 0 {
        work()
    } else {
        tasks::external(work)?
    }
}

fn prepare(request: Request, caller: u64) -> Option<Scene> {
    let (send, receive) = mpsc::channel();
    preparation::submit(vec![request], move |mut scenes| {
        if let Some(scene) = scenes.pop() {
            let _ = send.send(scene);
        }
    });
    loop {
        match receive.try_recv() {
            Ok(scene) => return Some(scene),
            Err(mpsc::TryRecvError::Disconnected) => return None,
            Err(mpsc::TryRecvError::Empty) => {
                if caller == 0 || tasks::oh_task_yield_pass() == 0 {
                    return None;
                }
            }
        }
    }
}

fn run(
    entry: &'static str,
    callback: *mut c_void,
    consumed: &[Tgi],
    work: impl FnOnce(u64) -> Option<(Tgi, Output)>,
) -> i8 {
    let caller = tasks::oh_task_current();
    let result = (|| {
        if callback.is_null() || !super::is_active() {
            return None;
        }
        let owner = scope::active_package().ok()??;
        let (source, output) = work(caller)?;
        if tasks::oh_task_current() != caller || !super::is_active() {
            return None;
        }
        scope::pictures::publish(&owner, source, output.resource, output.images, consumed)
    })();
    if tasks::oh_task_current() != caller {
        // Cancellation relinquishes the waiting COM wrapper.
        return 0;
    }
    if !callback.is_null() {
        if let Some(key) = result {
            if !photo_capture::deliver_key(callback, caller, key) {
                crate::saved_native_reader::record_unimplemented(entry);
                return 0;
            }
        } else {
            windows::scene::deliver_result(callback, caller, false, entry);
        }
    }
    i8::from(result.is_some())
}
