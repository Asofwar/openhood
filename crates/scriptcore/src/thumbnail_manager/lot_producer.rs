//! Only the saved-scene worker owns a renderer. The script thread lends
//! a request and a bounded output buffer while it yields its worker permit.
use crate::lot_thumbnail_frame::{LotThumbnailV1, RenderLotThumbnailV1};
use std::sync::RwLock;

static PRODUCER: RwLock<Option<RenderLotThumbnailV1>> = RwLock::new(None);

/// Register the lot renderer or wait for a borrowed frame before detaching.
#[no_mangle]
pub extern "system" fn oh_set_lot_thumbnail_producer_v1(
    producer: Option<RenderLotThumbnailV1>,
) -> i32 {
    let Ok(mut current) = PRODUCER.write() else {
        return 0;
    };
    if current.is_some() && producer.is_some() {
        return 0;
    }
    *current = producer;
    1
}

pub(super) fn render(request: LotThumbnailV1) -> Option<Vec<u8>> {
    let [width, height] = request.extent;
    if !(1..=512).contains(&width)
        || !(1..=512).contains(&height)
        || !request.view.into_iter().all(f32::is_finite)
    {
        return None;
    }
    let operation = || {
        let guard = PRODUCER.read().ok()?;
        let produce = (*guard)?;
        let mut png = vec![0; (width * height) as usize * 8 + 65536];
        // SAFETY: The read guard pins the producer through the call and the
        // request and all output bytes remain live until readback completes.
        let count = unsafe { produce(&request, png.as_mut_ptr(), png.len()) };
        if !(1..=png.len()).contains(&count) {
            return None;
        }
        png.truncate(count);
        Some(png)
    };
    if crate::tasks::oh_task_current() == 0 {
        operation()
    } else {
        crate::tasks::external(operation)?
    }
}
