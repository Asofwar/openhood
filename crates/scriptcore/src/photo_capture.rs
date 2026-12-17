//! One managed photo request owns both the wait and the result. The camera
//! runs on the application's scene worker while other script tasks can run.

use crate::photo_frame::{PhotoProducerV1, PHOTO_BYTES};
use anyhow::{ensure, Context, Result};
use std::ffi::c_void;
use std::sync::{OnceLock, RwLock};

type ResultSink = extern "system" fn(*mut c_void, u64, u64, u32, u32) -> i32;
static SINK: OnceLock<ResultSink> = OnceLock::new();
static PRODUCER: RwLock<Option<PhotoProducerV1>> = RwLock::new(None);

/// The result sink boxes a ResourceKey on the waiting P/Invoke stack.
pub(crate) fn deliver_key(callback: *mut c_void, caller: u64, key: oh_dbpf::Tgi) -> bool {
    !callback.is_null()
        && SINK
            .get()
            .is_some_and(|sink| sink(callback, caller, key.instance, key.type_id, key.group) == 1)
}

#[no_mangle]
pub extern "system" fn oh_enable_photo_results_v1(sink: Option<ResultSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| SINK.set(sink).is_ok()))
}

/// Replace only a detached producer. Detach waits for any active readback.
#[no_mangle]
pub extern "system" fn oh_set_photo_producer_v1(producer: Option<PhotoProducerV1>) -> i32 {
    let Ok(mut active) = PRODUCER.write() else {
        return 0;
    };
    if active.is_some() && producer.is_some() {
        return 0;
    }
    *active = producer;
    1
}

fn render(style: u32, subjects: &[u64]) -> Result<Vec<u8>> {
    let guard = PRODUCER
        .read()
        .map_err(|_| anyhow::anyhow!("poisoned photo producer"))?;
    let produce = guard.context("no saved scene for a photo")?;
    let mut image = vec![0; PHOTO_BYTES];
    // SAFETY: Both arrays live until the producer returns. The registration
    // read lock keeps the application callback alive for the same interval.
    let status = unsafe {
        produce(
            style,
            subjects.as_ptr(),
            subjects.len(),
            image.as_mut_ptr(),
            image.len(),
        )
    };
    ensure!(status == 1, "scene could not capture a photo");
    Ok(image)
}

pub(crate) fn request(style: u32, subjects: Option<Option<Vec<u64>>>, callback: *mut c_void) {
    use crate::saved_native_reader::record_unimplemented;
    const IMPORT: &str = "World_CapturePhoto";
    let caller = crate::tasks::oh_task_current();
    let (Some(subjects), Some(sink)) = (subjects, SINK.get()) else {
        record_unimplemented(IMPORT);
        return;
    };
    if callback.is_null() || caller == 0 {
        record_unimplemented(IMPORT);
        return;
    }
    // A cancelled task does not own a result. In particular, it must not
    // create a new resource after the corresponding world was detached.
    let Some(photo) = crate::tasks::external(|| render(style, &subjects.unwrap_or_default()))
    else {
        return;
    };
    let result = photo.and_then(|image| crate::photo_resource::store(&image));
    let (instance, type_id, group) = match &result {
        Ok(key) => (key.instance, key.type_id, key.group),
        Err(error) => {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr().lock(),
                "Cannot create memory photo: {error:#}"
            );
            (0, 0, 0)
        }
    };
    // The borrowed delegate is valid only on the resumed P/Invoke stack.
    let delivered = sink(callback, caller, instance, type_id, group);
    if result.is_err() || delivered != 1 {
        record_unimplemented(IMPORT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "system" fn image(
        style: u32,
        subjects: *const u64,
        count: usize,
        out: *mut u8,
        size: usize,
    ) -> i32 {
        if style != 0 || count != 3 || size != PHOTO_BYTES {
            return 0;
        }
        // SAFETY: render() lends this slice and an independent output buffer.
        let actors = unsafe { std::slice::from_raw_parts(subjects, count) };
        if actors != [u64::MAX, 6, u64::MAX] {
            return 0;
        }
        unsafe { out.write_bytes(42, size) };
        1
    }

    #[test]
    fn producer_honors_order_and_cannot_outlive_the_scene() {
        let _world = crate::saved_native_reader::TEST_WORLD.lock().unwrap();
        assert!(render(0, &[]).is_err());
        assert_eq!(oh_set_photo_producer_v1(Some(image)), 1);
        assert_eq!(oh_set_photo_producer_v1(Some(image)), 0);
        let ids = [u64::MAX, 6, u64::MAX];
        assert_eq!(render(0, &ids).unwrap(), vec![42; PHOTO_BYTES]);
        assert!(render(1, &ids).is_err());
        assert!(render(0, &ids[..2]).is_err());
        assert_eq!(oh_set_photo_producer_v1(None), 1);
        assert!(render(0, &ids).is_err());
    }
}
